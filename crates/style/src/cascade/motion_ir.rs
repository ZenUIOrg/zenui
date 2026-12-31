//! S06 计算值动效的类型化 IR：缓动函数、过渡与关键帧动画多层列表、单源解析器与跨层 `@keyframes` 解析。
//!
//! 全部类型保持 Tier-1 纯度（不暴露 `zenui-css` 类型、`Eq` 可确定性比较），并装箱在
//! [`super::computed_extras::Effects::motion`] 下，使无动效节点的 `ComputedStyle` 零增量。

use std::collections::BTreeMap;
use std::sync::Arc;

use super::computed_typed::TransitionEasing;
use super::facts::Environment;
use super::property::{CustomPropId, StandardProperty};
use super::sheet::{CompiledSheet, KeyframesDef, OriginLayerTable};
use super::shorthand::shorthand_targets;
use super::types::{CascadeDirection, FixedMs};
use super::{Origin, StyleLayers};

/// 确定性可比较的动效双精度标量（规范化 `-0.0` 与 `NaN`，支持 `Eq + Hash` 且保留完整 IEEE-754 精度）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MotionFloat(u64);

impl MotionFloat {
    /// 从 `f64` 构造规范化动效标量。
    #[must_use]
    pub fn from_f64(value: f64) -> Self {
        if value.is_nan() {
            Self(f64::NAN.to_bits())
        } else if value == 0.0 {
            Self(0.0_f64.to_bits())
        } else {
            Self(value.to_bits())
        }
    }

    /// 还原底层 `f64` 数值。
    #[must_use]
    pub const fn to_f64(self) -> f64 {
        f64::from_bits(self.0)
    }
}

/// `steps(n, <step-position>)` 的阶跃跳跃语义。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StepPosition {
    /// `jump-start` / `start`：在区间起点跃迁。
    JumpStart,
    /// `jump-end` / `end`：在区间终点跃迁（CSS 默认）。
    #[default]
    JumpEnd,
    /// `jump-none`：两端均不跃迁（`count >= 2`）。
    JumpNone,
    /// `jump-both`：起点与终点均跃迁。
    JumpBoth,
}

/// CSS Easing Level 2 `linear(...)` 归一化后的单个折线停点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinearEasingStop {
    /// 输出进度值（允许超出 `[0.0, 1.0]` 以表达回弹过冲）。
    pub value: MotionFloat,
    /// 归一化后的输入进度（`0.0..=1.0`，单调非递减）。
    pub progress: MotionFloat,
}

/// 类型化时间缓动函数（统一支持三次贝塞尔、阶跃与分段线性曲线）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum EasingFunction {
    /// 连续三次贝塞尔曲线（含 `linear`/`ease`/`ease-in`/`ease-out`/`ease-in-out`）。
    CubicBezier(TransitionEasing),
    /// 离散阶跃函数（`step-start`/`step-end`/`steps(...)`）。
    Steps {
        /// 阶跃段数（`>= 1`，`JumpNone` 时 `>= 2`）。
        count: u32,
        /// 跳跃位置语义。
        position: StepPosition,
    },
    /// 分段线性缓动曲线（已按 CSS Easing 2 完成停点展平与补齐）。
    Linear(Arc<[LinearEasingStop]>),
}

impl Default for EasingFunction {
    fn default() -> Self {
        Self::EASE
    }
}

impl EasingFunction {
    /// `linear`
    pub const LINEAR: Self = Self::CubicBezier(TransitionEasing::LINEAR);
    /// `ease`（CSS 初始值）
    pub const EASE: Self = Self::CubicBezier(TransitionEasing::EASE);
    /// `ease-in`
    pub const EASE_IN: Self = Self::CubicBezier(TransitionEasing::EASE_IN);
    /// `ease-out`
    pub const EASE_OUT: Self = Self::CubicBezier(TransitionEasing::EASE_OUT);
    /// `ease-in-out`
    pub const EASE_IN_OUT: Self = Self::CubicBezier(TransitionEasing::EASE_IN_OUT);
    /// `step-start` (`steps(1, jump-start)`)
    pub const STEP_START: Self = Self::Steps {
        count: 1,
        position: StepPosition::JumpStart,
    };
    /// `step-end` (`steps(1, jump-end)`)
    pub const STEP_END: Self = Self::Steps {
        count: 1,
        position: StepPosition::JumpEnd,
    };

    /// 若本缓动是连续三次贝塞尔曲线，返回底层 [`TransitionEasing`]。
    #[must_use]
    pub const fn as_cubic_bezier(&self) -> Option<TransitionEasing> {
        match self {
            Self::CubicBezier(cb) => Some(*cb),
            Self::Steps { .. } | Self::Linear(_) => None,
        }
    }

    /// 按 CSS Easing Level 2 规则在输入进度 `progress` 处采样输出进度。
    ///
    /// `before_flag` 在处于活动区间之前（例如负延迟回退或 `fill-mode: backwards` 起点前）为 `true`，
    /// 用于区分阶跃边界处的左极限与右极限。
    #[must_use]
    pub fn sample(&self, progress: f64, before_flag: bool) -> f64 {
        if !progress.is_finite() {
            return 0.0;
        }
        match self {
            Self::CubicBezier(cb) => sample_cubic_bezier(cb, progress),
            Self::Steps { count, position } => {
                sample_steps(*count, *position, progress, before_flag)
            }
            Self::Linear(stops) => sample_linear_easing(stops, progress),
        }
    }
}

/// 采样三次贝塞尔缓动曲线（区间内 32 次确定性二分，区间外按端点切线线性外推）。
fn sample_cubic_bezier(cb: &TransitionEasing, x: f64) -> f64 {
    let x1 = cb.x1.to_f64().clamp(0.0, 1.0);
    let y1 = cb.y1.to_f64();
    let x2 = cb.x2.to_f64().clamp(0.0, 1.0);
    let y2 = cb.y2.to_f64();
    if (x1 - y1).abs() <= 1e-9 && (x2 - y2).abs() <= 1e-9 {
        return x;
    }
    if x <= 0.0 {
        if x1 > 0.0 {
            return (y1 / x1) * x;
        }
        if x2 > 0.0 {
            return (y2 / x2) * x;
        }
        return 0.0;
    }
    if x >= 1.0 {
        if x2 < 1.0 {
            return 1.0 + ((1.0 - y2) / (1.0 - x2)) * (x - 1.0);
        }
        if x1 < 1.0 {
            return 1.0 + ((1.0 - y1) / (1.0 - x1)) * (x - 1.0);
        }
        return 1.0;
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..32 {
        let mid = 0.5 * (lo + hi);
        if cubic_axis(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    cubic_axis(y1, y2, 0.5 * (lo + hi))
}

#[inline]
fn cubic_axis(p1: f64, p2: f64, t: f64) -> f64 {
    let inv = 1.0 - t;
    3.0 * inv * inv * t * p1 + 3.0 * inv * t * t * p2 + t * t * t
}

/// 按 CSS Easing Level 2 阶跃函数算法采样。
fn sample_steps(count: u32, position: StepPosition, progress: f64, before_flag: bool) -> f64 {
    let steps = f64::from(count.max(1));
    let mut current_step = (progress * steps).floor();
    if matches!(position, StepPosition::JumpStart | StepPosition::JumpBoth) {
        current_step += 1.0;
    }
    if before_flag && ((progress * steps) % 1.0).abs() <= 1e-12 {
        current_step -= 1.0;
    }
    if progress >= 0.0 && current_step < 0.0 {
        current_step = 0.0;
    }
    let jumps = match position {
        StepPosition::JumpStart | StepPosition::JumpEnd => steps,
        StepPosition::JumpNone => (steps - 1.0).max(1.0),
        StepPosition::JumpBoth => steps + 1.0,
    };
    if progress <= 1.0 && current_step > jumps {
        current_step = jumps;
    }
    current_step / jumps
}

/// 按 CSS Easing Level 2 分段线性停点表采样（端点外沿最近非零跨度线段线性外推）。
fn sample_linear_easing(stops: &[LinearEasingStop], progress: f64) -> f64 {
    let Some(first) = stops.first() else {
        return progress;
    };
    let Some(last) = stops.last() else {
        return first.value.to_f64();
    };
    if stops.len() == 1 {
        return first.value.to_f64();
    }
    if progress < first.progress.to_f64() {
        let second = stops[1];
        let dx = second.progress.to_f64() - first.progress.to_f64();
        if dx <= 1e-12 {
            return first.value.to_f64();
        }
        let slope = (second.value.to_f64() - first.value.to_f64()) / dx;
        return first.value.to_f64() + slope * (progress - first.progress.to_f64());
    }
    if progress > last.progress.to_f64() {
        let prev = stops[stops.len() - 2];
        let dx = last.progress.to_f64() - prev.progress.to_f64();
        if dx <= 1e-12 {
            return last.value.to_f64();
        }
        let slope = (last.value.to_f64() - prev.value.to_f64()) / dx;
        return last.value.to_f64() + slope * (progress - last.progress.to_f64());
    }
    // 选择 `progress` 之前最后一个不大于它的停点及其后续点，保证平台跳变处取右侧值。
    let mut a_idx = 0usize;
    for (idx, stop) in stops.iter().enumerate() {
        if stop.progress.to_f64() <= progress {
            a_idx = idx;
        } else {
            break;
        }
    }
    let b_idx = (a_idx + 1).min(stops.len() - 1);
    let a = stops[a_idx];
    let b = stops[b_idx];
    let span = b.progress.to_f64() - a.progress.to_f64();
    if span <= 1e-12 {
        return a.value.to_f64();
    }
    let frac = (progress - a.progress.to_f64()) / span;
    a.value.to_f64() + (b.value.to_f64() - a.value.to_f64()) * frac
}

/// `transition-behavior` 取值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TransitionBehaviorVal {
    /// `normal`（默认：不启动离散属性过渡）。
    #[default]
    Normal,
    /// `allow-discrete`（允许离散属性与 `display` 在 50% / 区间端点过渡）。
    AllowDiscrete,
}

/// 单项 `transition-property` 目标。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TransitionTarget {
    /// `all`（匹配全部可过渡属性）。
    All,
    /// `none`（不匹配任何属性）。
    None,
    /// 标准 CSS 属性（物理长手、逻辑属性或简写；简写在匹配期自动展开到其长手集合）。
    Standard(StandardProperty),
    /// 自定义属性（`--*`，需经 `@property` 注册才会产生数值插值，否则按离散处理）。
    Custom(CustomPropId),
    /// 未识别的 `<custom-ident>`：保留在列表中以对齐多层时长/延迟下标，不匹配任何属性。
    Unknown(Arc<str>),
}

impl TransitionTarget {
    /// 判断本目标在指定书写方向下是否匹配目标标准物理属性（支持简写展开与方向感知逻辑属性映射）。
    #[must_use]
    pub fn matches_standard_in(&self, prop: StandardProperty, dir: CascadeDirection) -> bool {
        match self {
            Self::All => true,
            Self::None | Self::Custom(_) | Self::Unknown(_) => false,
            Self::Standard(target) => {
                if *target == prop {
                    return true;
                }
                let expanded = shorthand_targets(*target, dir);
                if !expanded.is_empty() {
                    if expanded.contains(&prop) {
                        return true;
                    }
                    // 部分简写（如 `border` -> `border-width` -> `border-top-width`）做二级展开。
                    if expanded
                        .iter()
                        .any(|&sub| shorthand_targets(sub, dir).contains(&prop))
                    {
                        return true;
                    }
                }
                logical_matches_physical(*target, prop, dir)
            }
        }
    }

    /// 默认按 `Ltr` 方向判断本目标是否匹配指定的标准物理属性。
    #[must_use]
    pub fn matches_standard(&self, prop: StandardProperty) -> bool {
        self.matches_standard_in(prop, CascadeDirection::Ltr)
    }

    /// 判断本目标是否匹配指定的已注册自定义属性。
    #[must_use]
    pub fn matches_custom(&self, id: CustomPropId) -> bool {
        match self {
            Self::All => true,
            Self::Custom(target) => *target == id,
            Self::None | Self::Standard(_) | Self::Unknown(_) => false,
        }
    }
}

fn logical_matches_physical(
    logical: StandardProperty,
    physical: StandardProperty,
    dir: CascadeDirection,
) -> bool {
    use StandardProperty as P;
    let is_rtl = dir == CascadeDirection::Rtl;
    let inline_start = |l, r| if is_rtl { r } else { l };
    let inline_end = |l, r| if is_rtl { l } else { r };
    match logical {
        P::InlineSize => physical == P::Width,
        P::BlockSize => physical == P::Height,
        P::MinInlineSize => physical == P::MinWidth,
        P::MaxInlineSize => physical == P::MaxWidth,
        P::MinBlockSize => physical == P::MinHeight,
        P::MaxBlockSize => physical == P::MaxHeight,
        P::MarginInlineStart => physical == inline_start(P::MarginLeft, P::MarginRight),
        P::MarginInlineEnd => physical == inline_end(P::MarginLeft, P::MarginRight),
        P::MarginBlockStart => physical == P::MarginTop,
        P::MarginBlockEnd => physical == P::MarginBottom,
        P::PaddingInlineStart => physical == inline_start(P::PaddingLeft, P::PaddingRight),
        P::PaddingInlineEnd => physical == inline_end(P::PaddingLeft, P::PaddingRight),
        P::PaddingBlockStart => physical == P::PaddingTop,
        P::PaddingBlockEnd => physical == P::PaddingBottom,
        P::InsetInlineStart => physical == inline_start(P::Left, P::Right),
        P::InsetInlineEnd => physical == inline_end(P::Left, P::Right),
        P::InsetBlockStart => physical == P::Top,
        P::InsetBlockEnd => physical == P::Bottom,
        P::BorderInlineStartWidth => {
            physical == inline_start(P::BorderLeftWidth, P::BorderRightWidth)
        }
        P::BorderInlineEndWidth => physical == inline_end(P::BorderLeftWidth, P::BorderRightWidth),
        P::BorderBlockStartWidth => physical == P::BorderTopWidth,
        P::BorderBlockEndWidth => physical == P::BorderBottomWidth,
        P::BorderInlineStartColor => {
            physical == inline_start(P::BorderLeftColor, P::BorderRightColor)
        }
        P::BorderInlineEndColor => physical == inline_end(P::BorderLeftColor, P::BorderRightColor),
        P::BorderBlockStartColor => physical == P::BorderTopColor,
        P::BorderBlockEndColor => physical == P::BorderBottomColor,
        P::BorderInlineStartStyle => {
            physical == inline_start(P::BorderLeftStyle, P::BorderRightStyle)
        }
        P::BorderInlineEndStyle => physical == inline_end(P::BorderLeftStyle, P::BorderRightStyle),
        P::BorderBlockStartStyle => physical == P::BorderTopStyle,
        P::BorderBlockEndStyle => physical == P::BorderBottomStyle,
        P::BorderStartStartRadius => {
            physical == inline_start(P::BorderTopLeftRadius, P::BorderTopRightRadius)
        }
        P::BorderStartEndRadius => {
            physical == inline_end(P::BorderTopLeftRadius, P::BorderTopRightRadius)
        }
        P::BorderEndStartRadius => {
            physical == inline_start(P::BorderBottomLeftRadius, P::BorderBottomRightRadius)
        }
        P::BorderEndEndRadius => {
            physical == inline_end(P::BorderBottomLeftRadius, P::BorderBottomRightRadius)
        }
        P::CornerStartStartShape => {
            physical == inline_start(P::CornerTopLeftShape, P::CornerTopRightShape)
        }
        P::CornerStartEndShape => {
            physical == inline_end(P::CornerTopLeftShape, P::CornerTopRightShape)
        }
        P::CornerEndStartShape => {
            physical == inline_start(P::CornerBottomLeftShape, P::CornerBottomRightShape)
        }
        P::CornerEndEndShape => {
            physical == inline_end(P::CornerBottomLeftShape, P::CornerBottomRightShape)
        }
        _ => false,
    }
}

/// 单项 `animation-name`。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AnimationNameVal {
    /// `none`
    None,
    /// 引用的 `@keyframes` 名称。
    Named(Arc<str>),
}

/// 单项 `animation-iteration-count`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimationIterationCountVal {
    /// 有限次（非负实数，支持小数如 `0.5`、`2.5`）。
    Finite(MotionFloat),
    /// `infinite`
    Infinite,
}

impl Default for AnimationIterationCountVal {
    fn default() -> Self {
        Self::Finite(MotionFloat::from_f64(1.0))
    }
}

/// 单项 `animation-direction`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AnimationDirectionVal {
    /// `normal`
    #[default]
    Normal,
    /// `reverse`
    Reverse,
    /// `alternate`
    Alternate,
    /// `alternate-reverse`
    AlternateReverse,
}

/// 单项 `animation-fill-mode`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AnimationFillModeVal {
    /// `none`
    #[default]
    None,
    /// `forwards`
    Forwards,
    /// `backwards`
    Backwards,
    /// `both`
    Both,
}

/// 单项 `animation-play-state`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AnimationPlayStateVal {
    /// `running`
    #[default]
    Running,
    /// `paused`
    Paused,
}

/// 按 CSS Transitions 1 列表循环规则展开后的单条过渡配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTransitionLayer {
    /// 目标属性。
    pub target: TransitionTarget,
    /// 持续时间（毫秒，非负）。
    pub duration_ms: i32,
    /// 延迟时间（毫秒，允许负值）。
    pub delay_ms: i32,
    /// 缓动曲线。
    pub easing: EasingFunction,
    /// 离散过渡行为。
    pub behavior: TransitionBehaviorVal,
}

/// 按 CSS Animations 1 列表循环规则展开后的单条关键帧动画配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedAnimationLayer {
    /// 关键帧名称。
    pub name: Arc<str>,
    /// 单周期持续时间（毫秒，非负）。
    pub duration_ms: i32,
    /// 延迟时间（毫秒，允许负值）。
    pub delay_ms: i32,
    /// 默认缓动曲线（可被单个 keyframe stop 覆写）。
    pub easing: EasingFunction,
    /// 迭代次数。
    pub iteration_count: AnimationIterationCountVal,
    /// 播放方向。
    pub direction: AnimationDirectionVal,
    /// 填充模式。
    pub fill_mode: AnimationFillModeVal,
    /// 播放状态。
    pub play_state: AnimationPlayStateVal,
}

/// 过渡与关键帧动画的完整类型化多层配置（稀疏装箱在 [`super::computed_extras::Effects::motion`] 下）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MotionStyle {
    /// `transition-property` 多层列表（`None` 表示初始值 `[all]`）。
    pub transition_properties: Option<Arc<[TransitionTarget]>>,
    /// `transition-duration` 多层列表（`None` 表示 `[0ms]`）。
    pub transition_durations: Option<Arc<[FixedMs]>>,
    /// `transition-delay` 多层列表（`None` 表示 `[0ms]`）。
    pub transition_delays: Option<Arc<[FixedMs]>>,
    /// `transition-timing-function` 多层列表（`None` 表示 `[ease]`）。
    pub transition_easings: Option<Arc<[EasingFunction]>>,
    /// `transition-behavior` 多层列表（`None` 表示 `[normal]`）。
    pub transition_behaviors: Option<Arc<[TransitionBehaviorVal]>>,
    /// `animation-name` 多层列表（`None` 表示 `[none]`）。
    pub animation_names: Option<Arc<[AnimationNameVal]>>,
    /// `animation-duration` 多层列表（`None` 表示 `[0ms]`）。
    pub animation_durations: Option<Arc<[FixedMs]>>,
    /// `animation-delay` 多层列表（`None` 表示 `[0ms]`）。
    pub animation_delays: Option<Arc<[FixedMs]>>,
    /// `animation-timing-function` 多层列表（`None` 表示 `[ease]`）。
    pub animation_easings: Option<Arc<[EasingFunction]>>,
    /// `animation-iteration-count` 多层列表（`None` 表示 `[1]`）。
    pub animation_iteration_counts: Option<Arc<[AnimationIterationCountVal]>>,
    /// `animation-direction` 多层列表（`None` 表示 `[normal]`）。
    pub animation_directions: Option<Arc<[AnimationDirectionVal]>>,
    /// `animation-fill-mode` 多层列表（`None` 表示 `[none]`）。
    pub animation_fill_modes: Option<Arc<[AnimationFillModeVal]>>,
    /// `animation-play-state` 多层列表（`None` 表示 `[running]`）。
    pub animation_play_states: Option<Arc<[AnimationPlayStateVal]>>,
}

impl MotionStyle {
    /// 判断全部字段是否均处于初始默认态（供折叠回 `None` 维持 `ComputedStyle` 规范相等）。
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.transition_properties.is_none()
            && self.transition_durations.is_none()
            && self.transition_delays.is_none()
            && self.transition_easings.is_none()
            && self.transition_behaviors.is_none()
            && self.animation_names.is_none()
            && self.animation_durations.is_none()
            && self.animation_delays.is_none()
            && self.animation_easings.is_none()
            && self.animation_iteration_counts.is_none()
            && self.animation_directions.is_none()
            && self.animation_fill_modes.is_none()
            && self.animation_play_states.is_none()
    }

    /// 按 CSS Transitions 1 规则循环对齐全部过渡子列表。
    #[must_use]
    pub fn resolved_transitions(&self) -> Vec<ResolvedTransitionLayer> {
        let default_props = [TransitionTarget::All];
        let props = self
            .transition_properties
            .as_deref()
            .unwrap_or(&default_props);
        let durs = self.transition_durations.as_deref().unwrap_or(&[]);
        let delays = self.transition_delays.as_deref().unwrap_or(&[]);
        let easings = self.transition_easings.as_deref().unwrap_or(&[]);
        let behaviors = self.transition_behaviors.as_deref().unwrap_or(&[]);
        props
            .iter()
            .enumerate()
            .map(|(i, target)| ResolvedTransitionLayer {
                target: target.clone(),
                duration_ms: durs
                    .get(i % durs.len().max(1))
                    .map_or(0, |d| d.millis().max(0)),
                delay_ms: delays
                    .get(i % delays.len().max(1))
                    .map_or(0, |d| d.millis()),
                easing: easings
                    .get(i % easings.len().max(1))
                    .cloned()
                    .unwrap_or_default(),
                behavior: behaviors
                    .get(i % behaviors.len().max(1))
                    .copied()
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// 按 CSS Animations 1 规则循环对齐全部关键帧动画子列表（跳过 `animation-name: none` 槽位）。
    #[must_use]
    pub fn resolved_animations(&self) -> Vec<ResolvedAnimationLayer> {
        let Some(names) = self.animation_names.as_deref() else {
            return Vec::new();
        };
        let durs = self.animation_durations.as_deref().unwrap_or(&[]);
        let delays = self.animation_delays.as_deref().unwrap_or(&[]);
        let easings = self.animation_easings.as_deref().unwrap_or(&[]);
        let counts = self.animation_iteration_counts.as_deref().unwrap_or(&[]);
        let dirs = self.animation_directions.as_deref().unwrap_or(&[]);
        let fills = self.animation_fill_modes.as_deref().unwrap_or(&[]);
        let states = self.animation_play_states.as_deref().unwrap_or(&[]);
        let mut out = Vec::new();
        for (i, name_val) in names.iter().enumerate() {
            let AnimationNameVal::Named(name) = name_val else {
                continue;
            };
            out.push(ResolvedAnimationLayer {
                name: Arc::clone(name),
                duration_ms: durs
                    .get(i % durs.len().max(1))
                    .map_or(0, |d| d.millis().max(0)),
                delay_ms: delays
                    .get(i % delays.len().max(1))
                    .map_or(0, |d| d.millis()),
                easing: easings
                    .get(i % easings.len().max(1))
                    .cloned()
                    .unwrap_or_default(),
                iteration_count: counts
                    .get(i % counts.len().max(1))
                    .copied()
                    .unwrap_or_default(),
                direction: dirs.get(i % dirs.len().max(1)).copied().unwrap_or_default(),
                fill_mode: fills
                    .get(i % fills.len().max(1))
                    .copied()
                    .unwrap_or_default(),
                play_state: states
                    .get(i % states.len().max(1))
                    .copied()
                    .unwrap_or_default(),
            });
        }
        out
    }

    /// 针对单个标准物理属性在指定书写方向下查找最后一条匹配的过渡配置（遵循 CSS Transitions 1 后写覆盖规则）。
    #[must_use]
    pub fn transition_for_standard_in(
        &self,
        prop: StandardProperty,
        dir: CascadeDirection,
    ) -> Option<ResolvedTransitionLayer> {
        let layers = self.resolved_transitions();
        layers
            .into_iter()
            .rev()
            .find(|layer| layer.target.matches_standard_in(prop, dir))
            .filter(|layer| layer.duration_ms > 0 || layer.delay_ms != 0)
    }

    /// 针对单个标准物理属性（默认 LTR）查找最后一条匹配的过渡配置。
    #[must_use]
    pub fn transition_for_standard(
        &self,
        prop: StandardProperty,
    ) -> Option<ResolvedTransitionLayer> {
        self.transition_for_standard_in(prop, CascadeDirection::Ltr)
    }

    /// 判断 `transition-property` 列表（忽略时长/延迟变化）在指定书写方向下是否仍匹配给定标准属性。
    ///
    /// 用于 CSS Transitions 1 规则：仅修改 `transition-duration` / `transition-delay` 不得取消正在运行中的同目标过渡，
    /// 只有 `transition-property` 不再包含该属性（如切到 `none` 或排除该属性）时才取消运行轨道。
    #[must_use]
    pub fn matches_transition_property_standard(
        &self,
        prop: StandardProperty,
        dir: CascadeDirection,
    ) -> bool {
        let default_props = [TransitionTarget::All];
        let props = self
            .transition_properties
            .as_deref()
            .unwrap_or(&default_props);
        props
            .iter()
            .any(|target| target.matches_standard_in(prop, dir))
    }

    /// 判断 `transition-property` 列表（忽略时长/延迟变化）是否仍匹配给定已注册自定义属性。
    #[must_use]
    pub fn matches_transition_property_custom(&self, id: CustomPropId) -> bool {
        let default_props = [TransitionTarget::All];
        let props = self
            .transition_properties
            .as_deref()
            .unwrap_or(&default_props);
        props.iter().any(|target| target.matches_custom(id))
    }

    /// 针对单个已注册自定义属性查找最后一条匹配的过渡配置。
    #[must_use]
    pub fn transition_for_custom(&self, id: CustomPropId) -> Option<ResolvedTransitionLayer> {
        let layers = self.resolved_transitions();
        layers
            .into_iter()
            .rev()
            .find(|layer| layer.target.matches_custom(id))
            .filter(|layer| layer.duration_ms > 0 || layer.delay_ms != 0)
    }

    /// 是否至少存在一条总耗时大于 0（或非零延迟）的过渡声明。
    #[must_use]
    pub fn has_any_transition(&self) -> bool {
        self.resolved_transitions()
            .iter()
            .any(|l| l.target != TransitionTarget::None && (l.duration_ms > 0 || l.delay_ms != 0))
    }

    /// 是否声明了至少一条命名 `@keyframes` 动画。
    #[must_use]
    pub fn has_any_animation(&self) -> bool {
        self.animation_names
            .as_deref()
            .is_some_and(|list| list.iter().any(|n| matches!(n, AnimationNameVal::Named(_))))
    }
}

#[path = "motion_ir_eval.rs"]
mod eval;

pub(crate) use eval::{
    apply_motion_longhand, eval_easing_function_single, inherit_motion_longhand,
    reset_motion_longhand,
};

// ============================================================================
// 跨原点与 `@layer` 的 `@keyframes` 级联查找
// ============================================================================

/// 在当前元素可见的样式层（`base < components < utilities`）内按 CSS Cascade 5 层序、
/// `@media`/`@supports` 激活条件与文档源码顺序解析生效的 `@keyframes` 定义表。
#[must_use]
pub fn collect_active_keyframes<'a>(
    layers: &StyleLayers<'a>,
    env: &Environment,
) -> BTreeMap<String, &'a KeyframesDef> {
    let has_any = layers
        .base
        .iter()
        .chain(layers.components)
        .chain(layers.utilities)
        .any(|s| !s.data.keyframes.is_empty());
    if !has_any {
        return BTreeMap::new();
    }
    let layer_table = OriginLayerTable::build(layers, env);
    let mut ranked: BTreeMap<String, ((u32, usize, usize), &'a KeyframesDef)> = BTreeMap::new();
    for (origin, sheets) in [
        (Origin::Base, layers.base),
        (Origin::Components, layers.components),
        (Origin::Utilities, layers.utilities),
    ] {
        layer_table.collect_origin_keyframes(origin, sheets, env, &mut ranked);
    }
    ranked.into_iter().map(|(k, (_, def))| (k, def)).collect()
}

/// 在给定已编译样式表切片（由低到高优先级）中按名称查找生效的 `@keyframes` 定义。
#[must_use]
pub fn resolve_keyframes_in_layers<'a>(
    layers: &StyleLayers<'a>,
    env: &Environment,
    name: &str,
) -> Option<&'a KeyframesDef> {
    collect_active_keyframes(layers, env).remove(name)
}

/// 从零散样式表（如 Tailwind 下沉层内置表 + 组件作用域表）收集某个命名的 `@keyframes`。
#[must_use]
pub fn lookup_keyframe_in_sheets<'a>(
    sheets: &'a [&'a CompiledSheet],
    env: &Environment,
    name: &str,
) -> Option<&'a KeyframesDef> {
    let layers = StyleLayers {
        base: &[],
        components: sheets,
        utilities: &[],
        inline: &[],
    };
    resolve_keyframes_in_layers(&layers, env, name)
}

#[cfg(all(test, feature = "runtime-css"))]
mod tests {
    use super::*;
    use crate::cascade::{
        CapabilityMatrix, CompiledSheet, ComputedStyle, Environment, Facts, Inherited, NodeFacts,
        ReducedMotionPref, Resolve, StyleLayers,
    };
    use zenui_css_value_parse::value::CssValue;

    #[test]
    fn easing_function_sampling_covers_bezier_steps_and_css_easing_2_linear() {
        assert!((EasingFunction::LINEAR.sample(0.37, false) - 0.37).abs() < 1e-6);
        let ease_mid = EasingFunction::EASE.sample(0.5, false);
        assert!(
            ease_mid > 0.75 && ease_mid < 0.85,
            "ease(0.5) expected ~0.802, got {ease_mid}"
        );

        let jump_end = EasingFunction::Steps {
            count: 4,
            position: StepPosition::JumpEnd,
        };
        assert!((jump_end.sample(0.0, false) - 0.0).abs() < 1e-9);
        assert!((jump_end.sample(0.24, false) - 0.0).abs() < 1e-9);
        assert!((jump_end.sample(0.25, false) - 0.25).abs() < 1e-9);
        assert!((jump_end.sample(0.25, true) - 0.0).abs() < 1e-9);

        let jump_start = EasingFunction::Steps {
            count: 4,
            position: StepPosition::JumpStart,
        };
        assert!((jump_start.sample(0.0, false) - 0.25).abs() < 1e-9);
        assert!((jump_start.sample(0.0, true) - 0.0).abs() < 1e-9);

        let jump_none = EasingFunction::Steps {
            count: 4,
            position: StepPosition::JumpNone,
        };
        assert!((jump_none.sample(0.0, false) - 0.0).abs() < 1e-9);
        assert!((jump_none.sample(0.25, false) - (1.0 / 3.0)).abs() < 1e-6);
        assert!((jump_none.sample(0.75, false) - 1.0).abs() < 1e-6);

        let jump_both = EasingFunction::Steps {
            count: 4,
            position: StepPosition::JumpBoth,
        };
        assert!((jump_both.sample(0.0, false) - 0.2).abs() < 1e-6);
        assert!((jump_both.sample(0.75, false) - 0.8).abs() < 1e-6);

        // CSS Easing 2 `linear(0, 0.25 25% 75%, 1)`：平台区间 `[0.25..0.75]` 恒为 0.25，段外线性外推。
        let linear_fn = EasingFunction::Linear(Arc::from([
            LinearEasingStop {
                value: MotionFloat::from_f64(0.0),
                progress: MotionFloat::from_f64(0.0),
            },
            LinearEasingStop {
                value: MotionFloat::from_f64(0.25),
                progress: MotionFloat::from_f64(0.25),
            },
            LinearEasingStop {
                value: MotionFloat::from_f64(0.25),
                progress: MotionFloat::from_f64(0.75),
            },
            LinearEasingStop {
                value: MotionFloat::from_f64(1.0),
                progress: MotionFloat::from_f64(1.0),
            },
        ]));
        assert!((linear_fn.sample(0.125, false) - 0.125).abs() < 1e-9);
        assert!((linear_fn.sample(0.5, false) - 0.25).abs() < 1e-9);
        assert!((linear_fn.sample(0.875, false) - 0.625).abs() < 1e-9);
        assert!((linear_fn.sample(-0.1, false) - (-0.1)).abs() < 1e-9);
    }

    #[test]
    fn motion_style_preserves_multilayer_lists_shorthand_matching_and_keyframes_layers() {
        assert!(
            std::mem::size_of::<ComputedStyle>() <= 1024,
            "ComputedStyle size budget exceeded"
        );
        let sheet = CompiledSheet::parse_css(
            "
            @layer low, high;
            @layer high {
                @keyframes pulse-x { from { opacity: 0.2; } to { opacity: 1; } }
            }
            @layer low {
                @keyframes pulse-x { from { opacity: 0.8; } to { opacity: 0.9; } }
            }
            @media (prefers-reduced-motion: reduce) {
                @keyframes pulse-x { from { opacity: 1; } to { opacity: 1; } }
            }
            .box {
                transition-property: padding, opacity, display;
                transition-duration: 200ms, 100ms;
                transition-delay: -50ms, 25ms, 0ms;
                transition-timing-function: steps(4, jump-none), linear(0, 0.25 25% 75%, 1);
                transition-behavior: normal, allow-discrete;
                animation: pulse-x 1.5s linear 100ms 2.5 alternate forwards paused;
            }
            ",
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("parse full cascade motion css");

        let node = NodeFacts::new("view").with_class("box");
        let env = Environment {
            capability: CapabilityMatrix::FULL_CASCADE,
            ..Environment::default()
        };
        let layers = StyleLayers {
            base: &[],
            components: &[&sheet],
            utilities: &[],
            inline: &[],
        };
        let trace = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(node),
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect("resolve");
        let motion = trace
            .style
            .effects
            .as_deref()
            .and_then(|e| e.motion.as_deref())
            .expect("typed MotionStyle");

        let trs = motion.resolved_transitions();
        assert_eq!(trs.len(), 3);
        assert!(
            trs[0]
                .target
                .matches_standard(StandardProperty::PaddingLeft)
        );
        assert_eq!(trs[0].duration_ms, 200);
        assert_eq!(trs[0].delay_ms, -50);
        assert_eq!(
            trs[0].easing,
            EasingFunction::Steps {
                count: 4,
                position: StepPosition::JumpNone,
            }
        );
        assert_eq!(trs[0].behavior, TransitionBehaviorVal::Normal);
        assert_eq!(trs[1].duration_ms, 100);
        assert_eq!(trs[1].delay_ms, 25);
        assert_eq!(trs[1].behavior, TransitionBehaviorVal::AllowDiscrete);
        assert!(matches!(trs[1].easing, EasingFunction::Linear(ref s) if s.len() == 4));
        // 第 3 条循环复用了 duration[0]=200ms 与 behavior[0]=Normal。
        assert_eq!(trs[2].duration_ms, 200);
        assert_eq!(trs[2].delay_ms, 0);
        assert_eq!(trs[2].behavior, TransitionBehaviorVal::Normal);

        let anims = motion.resolved_animations();
        assert_eq!(anims.len(), 1);
        assert_eq!(anims[0].name.as_ref(), "pulse-x");
        assert_eq!(anims[0].duration_ms, 1500);
        assert_eq!(anims[0].delay_ms, 100);
        assert_eq!(
            anims[0].iteration_count,
            AnimationIterationCountVal::Finite(MotionFloat::from_f64(2.5))
        );
        assert_eq!(anims[0].direction, AnimationDirectionVal::Alternate);
        assert_eq!(anims[0].fill_mode, AnimationFillModeVal::Forwards);
        assert_eq!(anims[0].play_state, AnimationPlayStateVal::Paused);

        // `@layer high` 必须击败后出现的 `@layer low`；`prefers-reduced-motion: reduce` 时无层媒体规则胜出。
        let kf_normal = resolve_keyframes_in_layers(&layers, &env, "pulse-x").expect("kf");
        match kf_normal.stops[0].decls[0].value.to_css_value() {
            CssValue::Number(v) => assert!((v - 0.2).abs() < 1e-6, "got {v}"),
            other => panic!("expected Number(0.2), got {other:?}"),
        }
        let mut env_reduced = env.clone();
        env_reduced.reduced_motion = ReducedMotionPref::Reduce;
        let kf_reduced = resolve_keyframes_in_layers(&layers, &env_reduced, "pulse-x").expect("kf");
        match kf_reduced.stops[0].decls[0].value.to_css_value() {
            CssValue::Number(v) => assert!((v - 1.0).abs() < 1e-6, "got {v}"),
            other => panic!("expected Number(1.0), got {other:?}"),
        }
    }

    #[test]
    fn linear_duplicate_endpoints_rtl_logical_targets_and_bare_double_dash() {
        // 1. CSS Easing 2：首/尾停点共享相同 progress 时，越界外推直接返回首/尾值。
        let dup_start = EasingFunction::Linear(Arc::from([
            LinearEasingStop {
                value: MotionFloat::from_f64(0.2),
                progress: MotionFloat::from_f64(0.0),
            },
            LinearEasingStop {
                value: MotionFloat::from_f64(0.8),
                progress: MotionFloat::from_f64(0.0),
            },
            LinearEasingStop {
                value: MotionFloat::from_f64(1.0),
                progress: MotionFloat::from_f64(1.0),
            },
        ]));
        assert!((dup_start.sample(-0.5, false) - 0.2).abs() < 1e-6);

        let dup_end = EasingFunction::Linear(Arc::from([
            LinearEasingStop {
                value: MotionFloat::from_f64(0.0),
                progress: MotionFloat::from_f64(0.0),
            },
            LinearEasingStop {
                value: MotionFloat::from_f64(0.2),
                progress: MotionFloat::from_f64(1.0),
            },
            LinearEasingStop {
                value: MotionFloat::from_f64(0.9),
                progress: MotionFloat::from_f64(1.0),
            },
        ]));
        assert!((dup_end.sample(1.5, false) - 0.9).abs() < 1e-6);

        // 2. 书写方向感知逻辑属性匹配（含 logical border-style）。
        let margin_start = TransitionTarget::Standard(StandardProperty::MarginInlineStart);
        assert!(
            margin_start.matches_standard_in(StandardProperty::MarginLeft, CascadeDirection::Ltr)
        );
        assert!(
            !margin_start.matches_standard_in(StandardProperty::MarginRight, CascadeDirection::Ltr)
        );
        assert!(
            margin_start.matches_standard_in(StandardProperty::MarginRight, CascadeDirection::Rtl)
        );
        assert!(
            !margin_start.matches_standard_in(StandardProperty::MarginLeft, CascadeDirection::Rtl)
        );

        let bis_style = TransitionTarget::Standard(StandardProperty::BorderInlineStartStyle);
        assert!(
            bis_style.matches_standard_in(StandardProperty::BorderLeftStyle, CascadeDirection::Ltr)
        );
        assert!(
            !bis_style
                .matches_standard_in(StandardProperty::BorderRightStyle, CascadeDirection::Ltr)
        );
        assert!(
            bis_style
                .matches_standard_in(StandardProperty::BorderRightStyle, CascadeDirection::Rtl)
        );

        // 3. `transition-property: --, opacity` 不得令整条列表解析失败，且保持 `opacity` 的槽位对齐。
        let env = Environment::new();
        let sheet = CompiledSheet::parse_css(
            ".t { transition-property: --, opacity; transition-duration: 100ms, 300ms; }",
            CapabilityMatrix::CURRENT,
        )
        .expect("parse --");
        let resolved = Resolve::resolve_layers(
            &StyleLayers {
                components: &[&sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(NodeFacts::new("view").with_class("t")),
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect("resolve");
        let motion = resolved
            .effects
            .as_deref()
            .and_then(|e| e.motion.as_deref())
            .expect("motion");
        let op_layer = motion
            .transition_for_standard_in(StandardProperty::Opacity, CascadeDirection::Ltr)
            .expect("opacity transition preserved");
        assert_eq!(op_layer.duration_ms, 300);
        assert!(motion.matches_transition_property_standard(
            StandardProperty::Opacity,
            CascadeDirection::Ltr
        ));
        assert!(
            !motion.matches_transition_property_standard(
                StandardProperty::Width,
                CascadeDirection::Ltr
            )
        );
    }
}

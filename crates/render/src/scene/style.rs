//! 场景样式：intrinsic 分类、class/inline 声明合并与解析后的绘制值。

use std::collections::HashMap;

use taffy::prelude::{
    AlignItems, AlignSelf as TaffyAlignSelf, Display as TaffyDisplay, FlexDirection, FlexWrap,
    FromFr, FromLength, GridAutoFlow as TaffyGridAutoFlow, GridPlacement, JustifyContent, Line,
    MaxTrackSizingFunction, MinTrackSizingFunction, Position as TaffyPosition, Style, TaffyAuto,
    TaffyMaxContent, TaffyMinContent, TaffyZero, TrackSizingFunction, length, percent,
};
use taffy::style::{
    Direction as TaffyDirection, GridTemplateComponent, GridTemplateRepetition,
    LengthPercentageAuto, RepetitionCount,
};
use zenui_presentation::{NodeId, SnapshotAttr, SnapshotElement};
use zenui_style::cascade::{
    FixedPercent, FixedPx, LegacyCoexistence, LengthPercentage, TransitionEasing,
    TransitionPropertyMask,
};
use zenui_style::theme::Theme;
use zenui_style::token::{LineHeight, RadiusValue, TokenId, TokenValue};
use zenui_style::{
    AlignSelf, BorderStyle, Breakpoint, Color, Condition, ContainerType, Cursor, Direction,
    Display, GridAutoFlow, GridSpan, GridTemplate, GridTrack, ImageAlignX, ImageAlignY, Layer,
    Length, LoopAnimation, ObjectFit, Overflow, OverflowWrap, PaintTransform, Position, Property,
    StyleDeclaration, StyleOrigin, StyleValue, TextAlign, TextDecoration, TextOverflow,
    TextWrapMode, WordBreak,
};

use crate::SceneError;
use crate::text;

use super::Visual;
pub(crate) use super::style_interp::{LegacyWinners, RadiusEndpoint, sample_cubic_bezier_f64};
pub use super::style_interp::{PaintTransition, Shadow};
use super::style_interp::{lerp, lerp_declared_color};

/// 场景理解的 intrinsic；其他 tag 是显式错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intrinsic {
    View,
    Form,
    Text,
    Button,
    Checkbox,
    TextInput,
    Overlay,
    Icon,
    Image,
}

impl Intrinsic {
    pub(super) fn from_tag(tag: &'static str) -> Option<Self> {
        match tag {
            "view" => Some(Self::View),
            "form" => Some(Self::Form),
            "text" => Some(Self::Text),
            "button" => Some(Self::Button),
            "checkbox" => Some(Self::Checkbox),
            "text-input" => Some(Self::TextInput),
            "overlay" => Some(Self::Overlay),
            "icon" => Some(Self::Icon),
            "image" => Some(Self::Image),
            _ => None,
        }
    }

    pub(super) const fn is_leaf(self) -> bool {
        matches!(
            self,
            Self::Checkbox | Self::TextInput | Self::Icon | Self::Image
        )
    }
}

/// class 与 inline 声明解析后的值；未声明的属性不参与覆盖。
///
/// token 引用在场景构建时按当前主题解析成具体值：class 的 token 与 inline
/// [`Color::Token`] 都成为 [`Color::Literal`]，几何与排版值成为逻辑点、字重
/// 或倍数。绘制因此只看到主题解析后的字面值，不再有第二套颜色分派。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedStyle {
    pub(super) background: Option<Color>,
    pub(super) text_color: Option<Color>,
    pub(super) border_color: Option<Color>,
    /// 每边声明的边框宽度，顺序为上、右、下、左；`None` 表示沿用 intrinsic。
    pub(super) border_widths: [Option<f32>; 4],
    pub(super) border_style: BorderStyle,
    /// 外轮廓宽度（逻辑点）；0 表示不绘制。
    pub(super) outline_width: f32,
    /// 外轮廓颜色；`None` 表示使用调色板的 ring 颜色。
    pub(super) outline_color: Option<Color>,
    /// 外轮廓与边框盒之间的间隙（逻辑点）。
    pub(super) outline_offset: f32,
    /// 声明的外轮廓圆角（逻辑点）；`None` 表示跟随元素圆角外扩。
    pub(super) outline_radius: Option<f32>,
    /// 外轮廓圆角是否取环带较短边的一半；与 [`Self::outline_radius`] 互斥。
    pub(super) outline_radius_full: bool,
    pub(super) radius: f32,
    pub(super) radius_full: bool,
    /// CSS 百分比或 `calc()`/`min()`/`max()`/`clamp()` 圆角；非 `None` 时在绘制阶段按边框盒宽高求值。
    pub(super) radius_lp: Option<LengthPercentage>,
    /// 非线性圆角（`full` / `Math`）的过渡中间帧端点与进度；稳态为 `None`。
    pub(super) radius_blend: Option<(RadiusEndpoint, RadiusEndpoint, f32)>,
    pub(super) opacity: f32,
    pub(super) z_index: Option<i32>,
    pub(super) overflow_x: Overflow,
    pub(super) overflow_y: Overflow,
    pub(super) scrollbar_width: Option<f32>,
    pub(super) mirrored: bool,
    /// 图标描边宽度；单位是图标 24 单位设计坐标。
    pub(super) icon_stroke: f32,
    /// 图像适配方式；只影响图像绘制。
    pub(super) object_fit: ObjectFit,
    /// 图像水平放置；`start`/`end` 在布局时按环境方向解析。
    pub(super) image_align_x: ImageAlignX,
    /// 图像垂直放置。
    pub(super) image_align_y: ImageAlignY,
    /// 主题解析后的绘制阴影；`None` 表示不绘制。
    pub(super) shadow: Option<Shadow>,
    /// 绘制变换；只影响像素位置与 damage。
    pub(super) transform: PaintTransform,
    /// 声明并解析后的 paint 过渡；`None` 表示直接跳到目标值。
    pub(super) transition: Option<PaintTransition>,
    /// 声明的循环绘制动画；静止值表示不循环。
    pub(super) animation: LoopAnimation,
    /// 级联 `animation-duration` 覆盖的循环动画周期（毫秒）；`None` 沿用旧内建周期。
    pub(super) loop_period_ms: Option<u32>,
    /// 级联 `animation-timing-function` 覆盖的循环动画缓动；`None` 沿用旧内建曲线。
    pub(super) loop_easing: Option<TransitionEasing>,
    /// 元素是否声明为尺寸条件的查询容器。
    pub(super) container: Option<ContainerType>,
    pub(super) text: text::TextStyle,
}

/// 未声明 `stroke-*` 时图标使用的设计单位描边宽度。
const DEFAULT_ICON_STROKE: f32 = 2.0;

impl ResolvedStyle {
    /// 没有任何声明的起点：颜色与边框未设置，圆角为 0，不透明度为 1，
    /// 未声明同级绘制顺序，文本使用 14 点、400 字重、1.35 倍行高与方向
    /// 相关起始对齐。
    pub(super) const fn initial() -> Self {
        Self {
            background: None,
            text_color: None,
            border_color: None,
            border_widths: [None; 4],
            border_style: BorderStyle::Solid,
            outline_width: 0.0,
            outline_color: None,
            outline_offset: 0.0,
            outline_radius: None,
            outline_radius_full: false,
            radius: 0.0,
            radius_full: false,
            radius_lp: None,
            radius_blend: None,
            opacity: 1.0,
            z_index: None,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            scrollbar_width: None,
            mirrored: false,
            icon_stroke: DEFAULT_ICON_STROKE,
            object_fit: ObjectFit::Contain,
            image_align_x: ImageAlignX::Center,
            image_align_y: ImageAlignY::Center,
            shadow: None,
            transform: PaintTransform::IDENTITY,
            transition: None,
            animation: LoopAnimation::None,
            loop_period_ms: None,
            loop_easing: None,
            container: None,
            text: text::TextStyle::DEFAULT,
        }
    }

    /// 背景色；`None` 表示沿用 intrinsic 的内建视觉。
    pub const fn background(self) -> Option<Color> {
        self.background
    }

    /// 文本颜色；`None` 表示使用调色板的文本色。
    pub const fn text_color(self) -> Option<Color> {
        self.text_color
    }

    /// 边框颜色；`None` 表示使用调色板的边框色。
    pub const fn border_color(self) -> Option<Color> {
        self.border_color
    }

    /// 四边都用同一声明设置的边框宽度（逻辑点）；`None` 表示沿用 intrinsic
    /// 默认或按边声明。
    pub const fn border_width(self) -> Option<f32> {
        let [top, right, bottom, left] = self.border_widths;
        match (top, right, bottom, left) {
            (Some(top), Some(right), Some(bottom), Some(left))
                if top == right && right == bottom && bottom == left =>
            {
                Some(top)
            }
            _ => None,
        }
    }

    /// 每边声明的边框宽度，顺序为上、右、下、左。
    pub(crate) const fn border_widths(self) -> [Option<f32>; 4] {
        self.border_widths
    }

    /// 边框绘制样式；`None` 不绘制任何边框。
    pub const fn border_style(self) -> BorderStyle {
        self.border_style
    }

    /// 外轮廓宽度（逻辑点）；0 表示不绘制。
    ///
    /// 外轮廓不参与布局，也不改变元素矩形、命中测试或辅助功能边界。
    pub const fn outline_width(self) -> f32 {
        self.outline_width
    }

    /// 外轮廓颜色；`None` 表示绘制使用调色板的 ring 颜色。
    pub const fn outline_color(self) -> Option<Color> {
        self.outline_color
    }

    /// 外轮廓与边框盒之间的间隙（逻辑点）。
    pub const fn outline_offset(self) -> f32 {
        self.outline_offset
    }

    /// 声明的外轮廓圆角半径（逻辑点）；`None` 表示跟随元素圆角外扩。
    pub const fn outline_radius(self) -> Option<f32> {
        self.outline_radius
    }

    /// 外轮廓圆角是否取环带较短边的一半；与 [`Self::outline_radius`] 互斥。
    pub const fn is_outline_radius_full(self) -> bool {
        self.outline_radius_full
    }

    /// 圆角半径（逻辑点）；只影响绘制，不裁剪子节点或命中区域。
    pub const fn radius(self) -> f32 {
        self.radius
    }

    /// 圆角是否取较短边的一半；与 [`Self::radius`] 互斥。
    pub const fn is_radius_full(self) -> bool {
        self.radius_full
    }

    /// 百分比或 `calc()`/`min()`/`max()`/`clamp()` 延迟圆角；`None` 表示使用定长或胶囊圆角。
    pub(crate) const fn radius_lp(self) -> Option<LengthPercentage> {
        self.radius_lp
    }

    /// 非线性圆角过渡状态（`full` / `Math` 端点插值）。
    pub(crate) const fn radius_blend(self) -> Option<(RadiusEndpoint, RadiusEndpoint, f32)> {
        self.radius_blend
    }

    /// 是否使用需按边框盒宽高求值的动态圆角（百分比、`calc()`、`Math` 或混合过渡）。
    pub(crate) const fn has_dynamic_radius(self) -> bool {
        self.radius_lp.is_some() || self.radius_blend.is_some()
    }

    /// 级联 `animation-duration` 覆盖的循环动画周期（毫秒）。
    pub(crate) const fn loop_period_ms(self) -> Option<u32> {
        self.loop_period_ms
    }

    /// 级联 `animation-timing-function` 覆盖的循环动画缓动控制点。
    pub(crate) const fn loop_easing(self) -> Option<TransitionEasing> {
        self.loop_easing
    }

    fn to_radius_endpoint(self) -> RadiusEndpoint {
        if let Some((from, _, t)) = self.radius_blend
            && t <= 0.0
        {
            return from;
        }
        if let Some((_, to, t)) = self.radius_blend
            && t >= 1.0
        {
            return to;
        }
        if let Some(lp) = self.radius_lp {
            RadiusEndpoint::Lp(lp)
        } else if self.radius_full {
            RadiusEndpoint::Full
        } else {
            RadiusEndpoint::Px(self.radius)
        }
    }

    /// 中途改目标时按当前边框盒拍平非线性 `radius_blend`，保证连续过渡且不递归嵌套。
    pub(super) fn snapshot_radius_for_retarget(&mut self, width: f32, height: f32) {
        if let Some((from, to, t)) = self.radius_blend {
            let (fx, fy) = from.eval(width.max(0.0), height.max(0.0));
            let (tx, ty) = to.eval(width.max(0.0), height.max(0.0));
            let rx = lerp(fx, tx, t).max(0.0);
            let ry = lerp(fy, ty, t).max(0.0);
            let ep = RadiusEndpoint::Resolved(rx, ry);
            self.radius_blend = Some((ep, ep, 1.0));
        }
    }

    /// 在给定逻辑边框盒宽高下求值有效的水平/垂直圆角半径 `(rx, ry)`（含 CSS 叠角缩减）。
    ///
    /// - 百分比与 `calc()` 圆角分别按盒宽、盒高解析水平与垂直半径（非正方形盒产生真实椭圆圆角）；
    /// - 胶囊圆角取较短边一半；
    /// - 按 CSS Backgrounds & Borders 3 规则对超界角半径做统一比例缩放。
    pub fn effective_radii(self, width: f32, height: f32) -> (f32, f32) {
        let width = width.max(0.0);
        let height = height.max(0.0);
        if width <= 0.0 || height <= 0.0 {
            return (0.0, 0.0);
        }
        let (rx, ry) = if let Some((from, to, t)) = self.radius_blend {
            let (fx, fy) = from.eval(width, height);
            let (tx, ty) = to.eval(width, height);
            (lerp(fx, tx, t).max(0.0), lerp(fy, ty, t).max(0.0))
        } else if let Some(lp) = self.radius_lp {
            (
                lp.resolve_px(width).max(0.0),
                lp.resolve_px(height).max(0.0),
            )
        } else if self.radius_full {
            let r = width.min(height) * 0.5;
            (r, r)
        } else {
            let r = self.radius.max(0.0);
            (r, r)
        };
        let scale_x = if rx > 0.0 { width / (2.0 * rx) } else { 1.0 };
        let scale_y = if ry > 0.0 { height / (2.0 * ry) } else { 1.0 };
        let f = 1.0_f32.min(scale_x).min(scale_y);
        (rx * f, ry * f)
    }

    /// 元素自身绘制的不透明度（0–1）；不作用于子节点。
    pub const fn opacity(self) -> f32 {
        self.opacity
    }

    /// 主题解析后的绘制阴影；`None` 表示不绘制。
    pub const fn shadow(self) -> Option<Shadow> {
        self.shadow
    }

    /// 绘制变换；只影响绘制与 damage，不改变布局、命中或辅助功能几何。
    pub const fn transform(self) -> PaintTransform {
        self.transform
    }

    /// 声明并解析后的 paint 过渡；`None` 表示绘制属性变化直接跳到最终值。
    pub const fn transition(self) -> Option<PaintTransition> {
        self.transition
    }

    /// 声明的循环绘制动画；静止值表示不循环。
    ///
    /// 是否实际采样由场景环境决定：减少动态与高对比度下直接使用静止值。
    pub const fn animation(self) -> LoopAnimation {
        self.animation
    }

    /// 覆盖不透明度；overlay 进出场把整体透明度乘到每个元素上。
    pub(super) const fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// 绘制属性在两个已解析样式之间的中间值，按 [`TransitionPropertyMask`] 逐项门控。
    ///
    /// 仅位于 `mask` 内的绘制属性参与插值，其余绘制属性及全部布局/排版/边框宽度始终立即取目标值；
    /// 未声明的颜色没有可插值的起点，直接使用目标值。
    pub(super) fn interpolate_paint(
        self,
        target: Self,
        progress: f32,
        mask: TransitionPropertyMask,
    ) -> Self {
        let mut result = target;
        if mask.contains(TransitionPropertyMask::BACKGROUND_COLOR) {
            result.background = lerp_declared_color(self.background, target.background, progress);
        }
        if mask.contains(TransitionPropertyMask::COLOR) {
            result.text_color = lerp_declared_color(self.text_color, target.text_color, progress);
        }
        if mask.contains(TransitionPropertyMask::BORDER_COLOR) {
            result.border_color =
                lerp_declared_color(self.border_color, target.border_color, progress);
        }
        if mask.contains(TransitionPropertyMask::OUTLINE_COLOR) {
            result.outline_color =
                lerp_declared_color(self.outline_color, target.outline_color, progress);
        }
        if mask.contains(TransitionPropertyMask::OPACITY) {
            result.opacity = lerp(self.opacity, target.opacity, progress).clamp(0.0, 1.0);
        }
        if mask.contains(TransitionPropertyMask::BORDER_RADIUS) {
            let split_linear = |st: Self| -> Option<(f64, f64)> {
                if st.radius_full || st.radius_blend.is_some() {
                    return None;
                }
                match st.radius_lp {
                    None => Some((0.0, f64::from(st.radius.max(0.0)))),
                    Some(LengthPercentage::Px(px)) => Some((0.0, px.to_f64_px().max(0.0))),
                    Some(LengthPercentage::Percent(p)) => Some((p.to_f64_percent().max(0.0), 0.0)),
                    Some(LengthPercentage::Calc { percent, px }) => {
                        Some((percent.to_f64_percent(), px.to_f64_px()))
                    }
                    Some(LengthPercentage::Math(_)) => None,
                }
            };
            if self.radius_lp.is_none()
                && target.radius_lp.is_none()
                && self.radius_blend.is_none()
                && target.radius_blend.is_none()
                && self.radius_full == target.radius_full
            {
                result.radius = lerp(self.radius, target.radius, progress).max(0.0);
                result.radius_lp = None;
                result.radius_blend = None;
            } else if let (Some((p0, x0)), Some((p1, x1))) =
                (split_linear(self), split_linear(target))
            {
                let t = f64::from(progress);
                let p = p0 + (p1 - p0) * t;
                let x = x0 + (x1 - x0) * t;
                result.radius_full = false;
                result.radius = 0.0;
                result.radius_blend = None;
                result.radius_lp = Some(if p.abs() <= 1e-9 {
                    LengthPercentage::Px(FixedPx::from_f64_px(x.max(0.0)))
                } else if x.abs() <= 1e-9 {
                    LengthPercentage::Percent(FixedPercent::from_f64_percent(p.max(0.0)))
                } else {
                    LengthPercentage::Calc {
                        percent: FixedPercent::from_f64_percent(p),
                        px: FixedPx::from_f64_px(x),
                    }
                });
            } else {
                result.radius_full = false;
                result.radius = 0.0;
                result.radius_lp = None;
                result.radius_blend = Some((
                    self.to_radius_endpoint(),
                    target.to_radius_endpoint(),
                    progress,
                ));
            }
        }
        if mask.contains(TransitionPropertyMask::BOX_SHADOW) {
            result.shadow = Shadow::lerp(self.shadow, target.shadow, progress);
        }
        if mask.contains(TransitionPropertyMask::TRANSFORM) {
            result.transform = self.transform.lerp(target.transform, progress);
        }
        result
    }

    /// 声明的同级绘制顺序；`None` 表示未声明，参与同级 0 层。
    ///
    /// 值只在同一父级的兄弟之间比较；声明任何值的元素同时建立自己的
    /// 层叠上下文。负值先于零与正值绘制，但仍在父元素自身之后。
    pub const fn z_index(self) -> Option<i32> {
        self.z_index
    }

    /// 水平轴声明的溢出处理方式。
    pub const fn overflow_x(self) -> Overflow {
        self.overflow_x
    }

    /// 设置垂直轴溢出；多行编辑器在没有显式声明时用它打开内部滚动。
    pub(super) fn set_overflow_y(&mut self, overflow: Overflow) {
        self.overflow_y = overflow;
    }

    /// 垂直轴声明的溢出处理方式。
    pub const fn overflow_y(self) -> Overflow {
        self.overflow_y
    }

    /// 水平轴实际生效的溢出：另一个轴非 `visible` 时，`visible` 轴计算成
    /// `auto`（与 CSS 的 visible→auto 规则一致），否则保持声明值。
    pub const fn effective_overflow_x(self) -> Overflow {
        if matches!(self.overflow_x, Overflow::Visible)
            && !matches!(self.overflow_y, Overflow::Visible)
        {
            Overflow::Auto
        } else {
            self.overflow_x
        }
    }

    /// 垂直轴实际生效的溢出。
    pub const fn effective_overflow_y(self) -> Overflow {
        if matches!(self.overflow_y, Overflow::Visible)
            && !matches!(self.overflow_x, Overflow::Visible)
        {
            Overflow::Auto
        } else {
            self.overflow_y
        }
    }

    /// 声明的覆盖式滚动条厚度（逻辑点）；`None` 表示使用默认厚度。
    pub const fn scrollbar_width(self) -> Option<f32> {
        self.scrollbar_width
    }

    /// 该元素声明的方向性图形是否在当前环境方向下镜像。
    ///
    /// 只有显式声明 `mirror-rtl` 的元素在 RTL 中为 `true`；普通图形不镜像。
    /// 图标叶节点据此选择镜像后的绘制几何。
    pub const fn mirrored(self) -> bool {
        self.mirrored
    }

    /// 图标描边宽度，单位是 24 单位设计坐标；默认 2。
    pub const fn icon_stroke(self) -> f32 {
        self.icon_stroke
    }

    /// 图像在内容盒内的适配方式；默认 `contain`。
    pub const fn object_fit(self) -> ObjectFit {
        self.object_fit
    }

    /// 图像水平放置；逻辑 `start`/`end` 在放置时按环境方向取物理边。
    pub const fn image_align_x(self) -> ImageAlignX {
        self.image_align_x
    }

    /// 图像垂直放置。
    pub const fn image_align_y(self) -> ImageAlignY {
        self.image_align_y
    }

    /// 元素声明为尺寸条件查询容器时的轴；`None` 表示不是容器。
    ///
    /// 后代条件查询最近的合格祖先：宽度条件接受两种容器，高度条件只接受
    /// [`ContainerType::Size`]。容器尺寸取内容盒。
    pub const fn container(self) -> Option<ContainerType> {
        self.container
    }

    /// 文本字号（逻辑点）。
    pub const fn font_size(self) -> f32 {
        self.text.size
    }

    /// 文本字重。
    pub const fn font_weight(self) -> u16 {
        self.text.weight
    }

    /// 行高相对字号的倍数。
    pub const fn line_height(self) -> f32 {
        self.text.line_height
    }

    /// 文本行在文本盒内的水平对齐，已按环境方向解析为物理边。
    ///
    /// 声明 `text-start`/`text-end` 的元素在 LTR 中报告 `Left`/`Right`，在 RTL
    /// 中报告 `Right`/`Left`；显式 `text-left`/`text-right` 不随方向改变。
    pub const fn text_align(self) -> TextAlign {
        self.text.align
    }

    /// 文本装饰线。
    pub const fn text_decoration(self) -> TextDecoration {
        self.text.decoration
    }

    /// 解析后的字距（逻辑点）；已按文本缩放后的字号换算。
    pub fn letter_spacing(self) -> f32 {
        self.text.letter_spacing.resolve(self.text.size)
    }

    /// 单行溢出的收尾方式。
    pub const fn text_overflow(self) -> TextOverflow {
        self.text.text_overflow
    }

    /// 声明的最大行数；`None` 表示没有行数限制。
    pub const fn line_clamp(self) -> Option<u16> {
        self.text.line_clamp
    }

    /// 软换行开关。
    pub const fn text_wrap(self) -> TextWrapMode {
        self.text.text_wrap
    }

    /// 单词内部断行规则。
    pub const fn word_break(self) -> WordBreak {
        self.text.word_break
    }

    /// 长词的紧急断行策略。
    pub const fn overflow_wrap(self) -> OverflowWrap {
        self.text.overflow_wrap
    }

    /// 场景构建使用的文本整形样式；不属于公共绘制值。
    pub(super) const fn text_style(self) -> text::TextStyle {
        self.text
    }
}

/// 尺寸条件解析时的环境尺寸。
///
/// 视口尺寸在每次构建时已知；container 尺寸来自最近合格祖先的内容盒，
/// 第一次布局时还没有测量值，因此是 `None`，所有 container 条件都不成立。
/// 这些值是解析输入，不进入快照、Node ID 或业务状态。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct SizeContext {
    pub(super) viewport_width: f32,
    pub(super) viewport_height: f32,
    /// 最近 inline-size 容器的内容宽度。
    pub(super) container_width: Option<f32>,
    /// 最近 size 容器的内容高度。
    pub(super) container_height: Option<f32>,
}

impl SizeContext {
    /// 只有视口尺寸、没有容器测量的上下文；第一次布局使用它。
    pub(super) const fn viewport(width: f32, height: f32) -> Self {
        Self {
            viewport_width: width,
            viewport_height: height,
            container_width: None,
            container_height: None,
        }
    }
}

/// 一条声明在解析时能看到的控件状态：语义字段来自已提交的快照，
/// hover/press/drag-over 来自宿主交互路径，placeholder 由控件类型与已提交
/// 文本派生；尺寸条件读取 [`SizeContext`]。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ElementState {
    pub(super) dark: bool,
    pub(super) hovered: bool,
    pub(super) focus: bool,
    pub(super) focus_visible: bool,
    pub(super) pressed: bool,
    pub(super) drag_over: bool,
    pub(super) disabled: bool,
    pub(super) checked: bool,
    pub(super) aria_pressed: bool,
    pub(super) selected: bool,
    pub(super) open: bool,
    pub(super) highlighted: bool,
    pub(super) placeholder: bool,
    pub(super) read_only: bool,
    pub(super) indeterminate: bool,
    pub(super) invalid: bool,
    pub(super) size: SizeContext,
}

impl ElementState {
    /// 条件是否成立。叠加条件要求每一层都成立，按书写顺序求值并在第一层不
    /// 成立时短路；尺寸条件读取主题里的断点阈值，缺失 token 是显式错误。
    ///
    /// 数据属性条件读元素已提交的 `data-*` 属性：`data-[<键>]` 命中属性存在，
    /// `data-[<键>=<值>]` 命中属性文本相等。
    fn active(
        self,
        condition: Condition,
        theme: &Theme,
        node: NodeId,
        attrs: &[SnapshotAttr],
    ) -> Result<bool, SceneError> {
        let at_least = |value: f32, breakpoint: Breakpoint| -> Result<bool, SceneError> {
            let token = TokenId::Breakpoint(breakpoint.token());
            let threshold = match theme
                .get(token)
                .map_err(|_| SceneError::MissingStyleToken { node, token })?
            {
                TokenValue::Breakpoint(points) => points as f32,
                _ => unreachable!("theme values are kind-checked on insert"),
            };
            Ok(value >= threshold)
        };
        for layer in condition.layers() {
            let active = match *layer {
                Layer::Dark => self.dark,
                Layer::Hover => self.hovered,
                Layer::Focus => self.focus,
                Layer::FocusVisible => self.focus_visible,
                Layer::Active => self.pressed,
                Layer::DragOver => self.drag_over,
                Layer::Disabled => self.disabled,
                Layer::Checked => self.checked,
                Layer::AriaPressed => self.aria_pressed,
                Layer::Selected => self.selected,
                Layer::Open => self.open,
                Layer::Highlighted => self.highlighted,
                Layer::Placeholder => self.placeholder,
                Layer::ReadOnly => self.read_only,
                Layer::Indeterminate => self.indeterminate,
                Layer::Invalid => self.invalid,
                Layer::ViewportWidth(breakpoint) => at_least(self.size.viewport_width, breakpoint)?,
                Layer::ViewportHeight(breakpoint) => {
                    at_least(self.size.viewport_height, breakpoint)?
                }
                Layer::ContainerWidth(breakpoint) => match self.size.container_width {
                    Some(width) => at_least(width, breakpoint)?,
                    None => false,
                },
                Layer::ContainerHeight(breakpoint) => match self.size.container_height {
                    Some(height) => at_least(height, breakpoint)?,
                    None => false,
                },
                Layer::Attr { key, value } => attrs.iter().any(|attr| {
                    attr.name() == key.name()
                        && value.is_none_or(|expected| attr.as_text() == Some(expected))
                }),
                Layer::Closed => !self.open,
                Layer::Unchecked => !self.checked && !self.indeterminate,
            };
            if !active {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[derive(Default)]
struct ExtentOverrides {
    width: Option<Length>,
    height: Option<Length>,
    min_width: Option<Length>,
    min_height: Option<Length>,
    max_width: Option<Length>,
    max_height: Option<Length>,
}

pub(super) type LegacyMissingTokens = Vec<(Property, SceneError)>;

pub(super) type LegacyStyleOutput = (
    Style,
    ResolvedStyle,
    Option<Cursor>,
    LegacyWinners,
    LegacyCoexistence,
    LegacyMissingTokens,
);

/// 按条件优先级与源码顺序把活动声明合并到 intrinsic 默认样式上。
///
/// 高 rank 的条件胜出；相同 rank 时后出现的声明覆盖先出现的。class 的 token
/// 引用与 inline [`Color::Token`] 都在这里按 `theme` 解析；主题缺少 token 是
/// 显式错误，不回退默认值。
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_style(
    mut style: Style,
    node: NodeId,
    declarations: &[StyleDeclaration],
    attrs: &[SnapshotAttr],
    state: ElementState,
    theme: &Theme,
    text_scale_percent: u16,
    direction: Direction,
) -> Result<LegacyStyleOutput, SceneError> {
    style.direction = taffy_direction(direction);
    let mut resolved = ResolvedStyle::initial();
    let mut extents = ExtentOverrides::default();
    let mut cursor = None;
    let mut winners: HashMap<Property, (StyleOrigin, Condition)> = HashMap::new();
    let mut deferred_missing: Vec<(Property, SceneError)> = Vec::new();
    for declaration in declarations {
        let condition = declaration.condition();
        // 宏在展开期就拒绝状态变体里的布局属性；手工构造的快照必须由场景
        // 守同一规则，否则一次 hover 会改变几何。容器声明决定后代条件的
        // 查询目标，任何条件变体都会让拓扑随环境漂移，同样只允许基础声明。
        if (condition.is_state_variant() && !declaration.property().is_paint())
            || (declaration.property() == Property::Container && condition != Condition::BASE)
        {
            return Err(SceneError::UnsupportedStyle {
                node,
                property: declaration.property(),
                value: declaration.value(),
            });
        }
        if !state.active(condition, theme, node, attrs)? {
            continue;
        }
        let origin = declaration.origin();
        let beats = match winners.get(&declaration.property()) {
            None => true,
            Some((best_origin, best_condition)) => match (origin, best_origin) {
                (StyleOrigin::Inline, StyleOrigin::Class) => true,
                (StyleOrigin::Class, StyleOrigin::Inline) => false,
                _ => condition.rank() >= best_condition.rank(),
            },
        };
        if !beats {
            continue;
        }
        let prop = declaration.property();
        winners.insert(prop, (origin, condition));
        deferred_missing.retain(|(p, _)| *p != prop);
        let applied = resolve_token(prop, declaration.value(), theme, node)
            .and_then(|value| resolve_color_token(value, theme, node))
            .and_then(|value| {
                apply_declaration(
                    &mut style,
                    &mut resolved,
                    &mut extents,
                    node,
                    prop,
                    value,
                    theme,
                )
            });
        match applied {
            Ok(Some(value)) => cursor = Some(value),
            Ok(None) => {}
            Err(err @ SceneError::MissingStyleToken { .. }) => deferred_missing.push((prop, err)),
            Err(err) => return Err(err),
        }
    }
    // 逻辑文本对齐与方向性图形在声明合并完成后一次解析：环境方向是输入，
    // 显式 left/right 保持物理边；镜像标记只在 RTL 生效。
    resolved.text.align = physical_text_align(resolved.text.align, direction);
    resolved.mirrored &= direction.is_rtl();
    // 文本缩放放大最终字号；固定 px 长度保持逻辑像素，`em` 宽度与高度
    // 因此要等这里缩放之后再解析。缩放前记录未缩放字号供级联并存投影（避免双重缩放）。
    let unscaled_font_size = resolved.text.size;
    resolved.text.size *= f32::from(text_scale_percent) / 100.0;
    if let Some(width) = extents.width {
        style.size.width = extent_dimension(width, resolved.text.size);
    }
    if let Some(height) = extents.height {
        style.size.height = extent_dimension(height, resolved.text.size);
    }
    if let Some(min_width) = extents.min_width {
        style.min_size.width = extent_limit(min_width, resolved.text.size);
    }
    if let Some(min_height) = extents.min_height {
        style.min_size.height = extent_limit(min_height, resolved.text.size);
    }
    if let Some(max_width) = extents.max_width {
        style.max_size.width = extent_limit(max_width, resolved.text.size);
    }
    if let Some(max_height) = extents.max_height {
        style.max_size.height = extent_limit(max_height, resolved.text.size);
    }
    let mut active_winners = LegacyWinners::default();
    for &property in winners.keys() {
        active_winners.insert(property);
    }
    let resolved_winner =
        |p| active_winners.contains(p) && !deferred_missing.iter().any(|(mp, _)| *mp == p);
    let has_all_style = resolved_winner(Property::BorderStyle);
    let side_props = [
        Property::BorderTop,
        Property::BorderRight,
        Property::BorderBottom,
        Property::BorderLeft,
    ];
    let mut border_styles_solid = [None; 4];
    let mut border_widths = [None; 4];
    let solid = resolved.border_style != BorderStyle::None;
    for (i, side_prop) in side_props.into_iter().enumerate() {
        if has_all_style
            || active_winners.contains(Property::BorderWidth)
            || active_winners.contains(side_prop)
        {
            border_styles_solid[i] = Some(solid);
        }
        if resolved_winner(Property::BorderWidth) || resolved_winner(side_prop) {
            border_widths[i] = Some(resolved.border_widths[i].unwrap_or(0.0).max(0.0));
        }
    }
    let legacy_coexistence = LegacyCoexistence {
        color: resolved_winner(Property::TextColor)
            .then_some(resolved.text_color)
            .flatten()
            .and_then(|c| match c {
                Color::Literal(rgba) => Some(rgba),
                Color::Token(_) | Color::TokenAlpha(_, _) => None,
            }),
        font_size_unscaled: resolved_winner(Property::FontSize).then_some(unscaled_font_size),
        line_height: resolved_winner(Property::LineHeight).then_some(resolved.text.line_height),
        border_styles_solid,
        border_widths,
        outline_width: resolved_winner(Property::OutlineWidth).then_some(resolved.outline_width),
        outline_style_solid: active_winners.contains(Property::OutlineWidth),
        container_type: resolved.container.map(Into::into),
        ..LegacyCoexistence::EMPTY
    };
    Ok((
        style,
        resolved,
        cursor,
        active_winners,
        legacy_coexistence,
        deferred_missing,
    ))
}

/// 动态宽度/高度的 Taffy 尺寸：百分比相对包含块，其余单位解析成逻辑点。
///
/// `Length::resolve` 对百分比返回 0，因此百分比必须在布局入口单独映射，
/// 不能先经过逻辑点换算。
fn extent_dimension(extent: Length, font_size: f32) -> taffy::prelude::Dimension {
    match extent.percent_value() {
        Some(percent_value) => percent(percent_value / 100.0),
        None => length(extent.resolve(font_size)),
    }
}

/// 动态最小/最大尺寸的 Taffy 尺寸；百分比相对包含块，其余单位按文本缩放
/// 后的字号解析成逻辑点。与 [`extent_dimension`] 的区别只是目标类型：
/// 最小/最大尺寸接受 `auto` 之外的同一组长度。
fn extent_limit(extent: Length, font_size: f32) -> LengthPercentageAuto {
    match extent.percent_value() {
        Some(percent_value) => percent(percent_value / 100.0),
        None => length(extent.resolve(font_size)),
    }
}

/// 把一条声明里的 token 引用换成主题给出的具体值。
///
/// 属性与 token 类别必须匹配；不匹配按不支持样式报告，不做单位猜测。
fn resolve_token(
    property: Property,
    value: StyleValue,
    theme: &Theme,
    node: NodeId,
) -> Result<StyleValue, SceneError> {
    let StyleValue::Token(token) = value else {
        return Ok(value);
    };
    let resolved = theme
        .get(token)
        .map_err(|_| SceneError::MissingStyleToken { node, token })?;
    let value = match (property, resolved) {
        (
            Property::PaddingX
            | Property::PaddingY
            | Property::PaddingTop
            | Property::PaddingRight
            | Property::PaddingBottom
            | Property::PaddingLeft
            | Property::Gap
            | Property::RowGap
            | Property::ColumnGap
            | Property::MinWidth
            | Property::MinHeight
            | Property::MaxWidth
            | Property::MaxHeight
            | Property::Width
            | Property::Height
            | Property::InsetTop
            | Property::InsetRight
            | Property::InsetBottom
            | Property::InsetLeft
            | Property::OutlineOffset,
            TokenValue::Spacing(points),
        ) => StyleValue::Points(points),
        (
            Property::GridTemplateColumns | Property::GridTemplateRows,
            TokenValue::Spacing(points),
        ) => StyleValue::GridTemplate(GridTemplate::single(GridTrack::Fixed(points))),
        (Property::GridAutoColumns | Property::GridAutoRows, TokenValue::Spacing(points)) => {
            StyleValue::GridTrack(GridTrack::Fixed(points))
        }
        (Property::Radius | Property::OutlineRadius, TokenValue::Radius(value)) => {
            StyleValue::Radius(value)
        }
        (Property::ZIndex, TokenValue::ZLayer(layer)) => StyleValue::ZIndex(layer),
        (Property::ScrollbarWidth, TokenValue::ScrollbarWidth(points)) => {
            StyleValue::Points(points)
        }
        (Property::FontSize, TokenValue::FontSize(points)) => StyleValue::Points(points),
        (Property::FontWeight, TokenValue::FontWeight(weight)) => StyleValue::Weight(weight),
        (Property::LineHeight, TokenValue::LineHeight(value)) => StyleValue::LineHeight(value),
        (Property::LetterSpacing, TokenValue::LetterSpacing(value)) => {
            StyleValue::LetterSpacing(value)
        }
        (
            Property::BorderWidth
            | Property::BorderTop
            | Property::BorderRight
            | Property::BorderBottom
            | Property::BorderLeft
            | Property::IconStroke
            | Property::OutlineWidth,
            TokenValue::BorderWidth(points),
        ) => StyleValue::Points(points),
        (
            Property::Background
            | Property::TextColor
            | Property::BorderColor
            | Property::OutlineColor,
            TokenValue::Color(color),
        ) => StyleValue::Color(Color::Literal(color)),
        (Property::Shadow, TokenValue::Shadow(shadow)) => StyleValue::Shadow(shadow),
        (Property::Opacity, TokenValue::Opacity(percent)) => StyleValue::Opacity(percent),
        (Property::Transform, TokenValue::Transform(transform)) => StyleValue::Transform(transform),
        _ => {
            return Err(SceneError::UnsupportedStyle {
                node,
                property,
                value,
            });
        }
    };
    Ok(value)
}

/// 把 inline 声明里的 [`Color::Token`] 换成主题给出的 RGBA 字节。
///
/// class 颜色已经在 [`resolve_token`] 中成为字面值；这里覆盖 typed inline
/// 颜色，两者使用同一份主题与同一个缺失错误。
fn resolve_color_token(
    value: StyleValue,
    theme: &Theme,
    node: NodeId,
) -> Result<StyleValue, SceneError> {
    let (token, alpha) = match value {
        StyleValue::Color(Color::Token(token)) => (token, None),
        StyleValue::Color(Color::TokenAlpha(token, percent)) => (token, Some(percent)),
        _ => return Ok(value),
    };
    let mut rgba = theme
        .color(token)
        .map_err(|missing| SceneError::MissingStyleToken {
            node,
            token: missing.token(),
        })?;
    if let Some(percent) = alpha {
        rgba[3] = scale_alpha(rgba[3], percent);
    }
    Ok(StyleValue::Color(Color::Literal(rgba)))
}

/// 把主题给出的 alpha 通道按百分比缩放；四舍五入，百分比是 0–100。
fn scale_alpha(alpha: u8, percent: u8) -> u8 {
    let scaled = (u32::from(alpha) * u32::from(percent) + 50) / 100;
    u8::try_from(scaled).unwrap_or(u8::MAX)
}

fn apply_declaration(
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    extents: &mut ExtentOverrides,
    node: NodeId,
    property: Property,
    value: StyleValue,
    theme: &Theme,
) -> Result<Option<Cursor>, SceneError> {
    match (property, value) {
        (Property::PaddingX, StyleValue::Points(points)) => {
            let points = points as f32;
            style.padding.left = length(points);
            style.padding.right = length(points);
        }
        (Property::PaddingY, StyleValue::Points(points)) => {
            let points = points as f32;
            style.padding.top = length(points);
            style.padding.bottom = length(points);
        }
        (Property::PaddingTop, StyleValue::Points(points)) => {
            style.padding.top = length(points as f32);
        }
        (Property::PaddingRight, StyleValue::Points(points)) => {
            style.padding.right = length(points as f32);
        }
        (Property::PaddingBottom, StyleValue::Points(points)) => {
            style.padding.bottom = length(points as f32);
        }
        (Property::PaddingLeft, StyleValue::Points(points)) => {
            style.padding.left = length(points as f32);
        }
        (Property::Gap, StyleValue::Points(points)) => {
            let points = points as f32;
            style.gap.width = length(points);
            style.gap.height = length(points);
        }
        (Property::ColumnGap, StyleValue::Points(points)) => {
            style.gap.width = length(points as f32);
        }
        (Property::RowGap, StyleValue::Points(points)) => {
            style.gap.height = length(points as f32);
        }
        (Property::Display, StyleValue::Display(display)) => {
            style.display = match display {
                Display::Flex => TaffyDisplay::Flex,
                Display::Grid => TaffyDisplay::Grid,
            };
        }
        (Property::GridTemplateColumns, StyleValue::GridTemplate(template)) => {
            style.grid_template_columns = grid_template(template);
        }
        (Property::GridTemplateRows, StyleValue::GridTemplate(template)) => {
            style.grid_template_rows = grid_template(template);
        }
        (Property::GridAutoColumns, StyleValue::GridTrack(track)) => {
            style.grid_auto_columns = vec![taffy_track(track)];
        }
        (Property::GridAutoRows, StyleValue::GridTrack(track)) => {
            style.grid_auto_rows = vec![taffy_track(track)];
        }
        (Property::GridAutoFlow, StyleValue::GridAutoFlow(flow)) => {
            style.grid_auto_flow = match flow {
                GridAutoFlow::Row => TaffyGridAutoFlow::Row,
                GridAutoFlow::Column => TaffyGridAutoFlow::Column,
                GridAutoFlow::RowDense => TaffyGridAutoFlow::RowDense,
                GridAutoFlow::ColumnDense => TaffyGridAutoFlow::ColumnDense,
            };
        }
        (Property::GridColumn, StyleValue::GridSpan(span)) => {
            style.grid_column = grid_line(span);
        }
        (Property::GridRow, StyleValue::GridSpan(span)) => {
            style.grid_row = grid_line(span);
        }
        (Property::FlexDirection, StyleValue::Row) => style.flex_direction = FlexDirection::Row,
        (Property::FlexDirection, StyleValue::Column) => {
            style.flex_direction = FlexDirection::Column;
        }
        (Property::FlexWrap, StyleValue::Wrap) => style.flex_wrap = FlexWrap::Wrap,
        (Property::AlignItems, StyleValue::CenterItems) => style.align_items = AlignItems::CENTER,
        (Property::AlignSelf, StyleValue::AlignSelf(value)) => {
            style.align_self = Some(match value {
                AlignSelf::Start => TaffyAlignSelf::START,
                AlignSelf::Center => TaffyAlignSelf::CENTER,
                AlignSelf::End => TaffyAlignSelf::END,
                AlignSelf::Stretch => TaffyAlignSelf::STRETCH,
            });
        }
        (Property::JustifyContent, StyleValue::SpaceBetween) => {
            style.justify_content = JustifyContent::SPACE_BETWEEN;
        }
        (Property::JustifyContent, StyleValue::Center) => {
            style.justify_content = JustifyContent::CENTER;
        }
        (Property::Width, StyleValue::FullWidth) => {
            style.size.width = percent(1.0);
            extents.width = None;
        }
        (Property::Height, StyleValue::FullHeight) => {
            style.size.height = percent(1.0);
            extents.height = None;
        }
        (Property::Width, StyleValue::Points(points)) => {
            style.size.width = length(points as f32);
            extents.width = None;
        }
        (Property::Height, StyleValue::Points(points)) => {
            style.size.height = length(points as f32);
            extents.height = None;
        }
        (Property::Width, StyleValue::Length(extent)) => extents.width = Some(extent),
        (Property::Height, StyleValue::Length(extent)) => extents.height = Some(extent),
        (Property::MaxHeight, StyleValue::Length(extent)) => extents.max_height = Some(extent),
        (Property::MinWidth, StyleValue::Points(points)) => {
            style.min_size.width = length(points as f32);
        }
        (Property::MinHeight, StyleValue::Points(points)) => {
            style.min_size.height = length(points as f32);
        }
        (Property::MinWidth, StyleValue::Length(extent)) => extents.min_width = Some(extent),
        (Property::MinHeight, StyleValue::Length(extent)) => extents.min_height = Some(extent),
        (Property::MaxWidth, StyleValue::Points(points)) => {
            style.max_size.width = length(points as f32);
        }
        (Property::MaxHeight, StyleValue::Points(points)) => {
            style.max_size.height = length(points as f32);
            extents.max_height = None;
        }
        (Property::MaxWidth, StyleValue::Length(extent)) => extents.max_width = Some(extent),
        (Property::Position, StyleValue::Position(position)) => {
            style.position = match position {
                Position::Static => TaffyPosition::Static,
                Position::Relative => TaffyPosition::Relative,
                Position::Absolute => TaffyPosition::Absolute,
            };
        }
        (Property::InsetTop, StyleValue::Points(points)) => {
            style.inset.top = length(points as f32);
        }
        (Property::InsetRight, StyleValue::Points(points)) => {
            style.inset.right = length(points as f32);
        }
        (Property::InsetBottom, StyleValue::Points(points)) => {
            style.inset.bottom = length(points as f32);
        }
        (Property::InsetLeft, StyleValue::Points(points)) => {
            style.inset.left = length(points as f32);
        }
        (Property::ZIndex, StyleValue::ZIndex(layer)) => {
            resolved.z_index = Some(i32::from(layer));
        }
        (Property::OverflowX, StyleValue::Overflow(overflow)) => {
            resolved.overflow_x = overflow;
        }
        (Property::OverflowY, StyleValue::Overflow(overflow)) => {
            resolved.overflow_y = overflow;
        }
        (Property::ScrollbarWidth, StyleValue::Points(points)) => {
            resolved.scrollbar_width = Some(points as f32);
        }
        (Property::AspectRatio, StyleValue::AspectRatio(ratio)) => {
            style.aspect_ratio = Some(ratio.ratio());
        }
        (Property::FlexGrow, StyleValue::Grow) => {
            style.flex_grow = 1.0;
            style.flex_shrink = 1.0;
            style.flex_basis = length(0.0);
        }
        (Property::FlexShrink, StyleValue::Shrink) => style.flex_shrink = 0.0,
        (Property::Background, StyleValue::Color(color)) => resolved.background = Some(color),
        (Property::TextColor, StyleValue::Color(color)) => resolved.text_color = Some(color),
        (Property::BorderColor, StyleValue::Color(color)) => resolved.border_color = Some(color),
        (Property::BorderWidth, StyleValue::Points(points)) => {
            resolved.border_widths = [Some(points as f32); 4];
        }
        (Property::BorderTop, StyleValue::Points(points)) => {
            resolved.border_widths[0] = Some(points as f32);
        }
        (Property::BorderRight, StyleValue::Points(points)) => {
            resolved.border_widths[1] = Some(points as f32);
        }
        (Property::BorderBottom, StyleValue::Points(points)) => {
            resolved.border_widths[2] = Some(points as f32);
        }
        (Property::BorderLeft, StyleValue::Points(points)) => {
            resolved.border_widths[3] = Some(points as f32);
        }
        (Property::BorderStyle, StyleValue::BorderStyle(style_value)) => {
            resolved.border_style = style_value;
        }
        (Property::OutlineWidth, StyleValue::Points(points)) => {
            resolved.outline_width = points as f32;
        }
        (Property::OutlineColor, StyleValue::Color(color)) => {
            resolved.outline_color = Some(color);
        }
        (Property::OutlineOffset, StyleValue::Points(points)) => {
            resolved.outline_offset = points as f32;
        }
        (Property::OutlineRadius, StyleValue::Points(points)) => {
            resolved.outline_radius = Some(points as f32);
            resolved.outline_radius_full = false;
        }
        (Property::OutlineRadius, StyleValue::Radius(RadiusValue::Points(points))) => {
            resolved.outline_radius = Some(points as f32);
            resolved.outline_radius_full = false;
        }
        (Property::OutlineRadius, StyleValue::Radius(RadiusValue::Full)) => {
            resolved.outline_radius = None;
            resolved.outline_radius_full = true;
        }
        (Property::Radius, StyleValue::Points(points)) => {
            resolved.radius = points as f32;
            resolved.radius_full = false;
        }
        (Property::Radius, StyleValue::Radius(RadiusValue::Points(points))) => {
            resolved.radius = points as f32;
            resolved.radius_full = false;
        }
        (Property::Radius, StyleValue::Radius(RadiusValue::Full)) => {
            resolved.radius = 0.0;
            resolved.radius_full = true;
        }
        (Property::Opacity, StyleValue::Opacity(percent)) => {
            resolved.opacity = f32::from(percent) / 100.0;
        }
        (Property::FontSize, StyleValue::Points(points)) => {
            resolved.text.size = points as f32;
        }
        (Property::FontWeight, StyleValue::Weight(weight)) => {
            resolved.text.weight = weight;
        }
        (Property::LineHeight, StyleValue::LineHeight(line)) => {
            resolved.text.line_height = line_multiplier(line);
        }
        (Property::TextAlign, StyleValue::TextAlign(align)) => {
            resolved.text.align = align;
        }
        (Property::TextDecoration, StyleValue::TextDecoration(decoration)) => {
            resolved.text.decoration = decoration;
        }
        (Property::TextOverflow, StyleValue::TextOverflow(overflow)) => {
            resolved.text.text_overflow = overflow;
        }
        (Property::LineClamp, StyleValue::LineClamp(lines)) => {
            // 0 只可能来自手工构造的声明；按一行处理，避免退化成“无限制”。
            resolved.text.line_clamp = Some(lines.max(1));
        }
        (Property::LetterSpacing, StyleValue::LetterSpacing(spacing)) => {
            resolved.text.letter_spacing = spacing;
        }
        (Property::WordBreak, StyleValue::WordBreak(word_break)) => {
            resolved.text.word_break = word_break;
        }
        (Property::TextWrap, StyleValue::TextWrap(text_wrap)) => {
            resolved.text.text_wrap = text_wrap;
        }
        (Property::OverflowWrap, StyleValue::OverflowWrap(overflow_wrap)) => {
            resolved.text.overflow_wrap = overflow_wrap;
        }
        (Property::MirrorInRtl, StyleValue::MirrorInRtl) => {
            resolved.mirrored = true;
        }
        (Property::IconStroke, StyleValue::Points(points)) => {
            resolved.icon_stroke = points as f32;
        }
        (Property::ObjectFit, StyleValue::ObjectFit(fit)) => {
            resolved.object_fit = fit;
        }
        (Property::ObjectPositionX, StyleValue::ImageAlignX(align)) => {
            resolved.image_align_x = align;
        }
        (Property::ObjectPositionY, StyleValue::ImageAlignY(align)) => {
            resolved.image_align_y = align;
        }
        (Property::Shadow, StyleValue::Shadow(value)) => {
            let color =
                theme
                    .color(value.color())
                    .map_err(|missing| SceneError::MissingStyleToken {
                        node,
                        token: missing.token(),
                    })?;
            resolved.shadow = Some(Shadow::new(
                value.offset_x() as f32,
                value.offset_y() as f32,
                value.blur() as f32,
                value.spread() as f32,
                color,
            ));
        }
        (Property::Shadow, StyleValue::Token(_)) => {
            // token 已在 `resolve_token` 中换成具体阴影；到这里说明类别不匹配。
            return Err(SceneError::UnsupportedStyle {
                node,
                property,
                value,
            });
        }
        (Property::Transform, StyleValue::Transform(transform)) => {
            resolved.transform = transform;
        }
        (Property::Transition, StyleValue::Transition(transition)) => {
            let duration = theme
                .motion_duration(transition.duration())
                .map_err(|missing| SceneError::MissingStyleToken {
                    node,
                    token: missing.token(),
                })?;
            let easing = theme
                .motion_easing(transition.easing())
                .map_err(|missing| SceneError::MissingStyleToken {
                    node,
                    token: missing.token(),
                })?;
            resolved.transition = (duration > 0).then(|| PaintTransition::new(duration, easing));
        }
        (Property::Animation, StyleValue::Animation(animation)) => {
            resolved.animation = animation;
        }
        (Property::Container, StyleValue::Container(container)) => {
            resolved.container = Some(container);
        }
        // 光标不是绘制值：命中目标、角色默认与禁用/抓取瞬态由场景发射阶段
        // 解析，绘制记录与 damage 不因光标变化而失效。
        (Property::Cursor, StyleValue::Cursor(cursor)) => return Ok(Some(cursor)),
        _ => {
            return Err(SceneError::UnsupportedStyle {
                node,
                property,
                value,
            });
        }
    }
    Ok(None)
}

/// 显式网格模板到 Taffy 轨道组件。
///
/// 场景是封闭词汇与 Taffy 之间的唯一映射点：模板只含显式轨道，放不下的
/// 项由 Taffy 的自动放置生成隐式轨道。手工构造的 0 次重复按无模板处理，
/// 与 class 词表的 1–12 约束一致。
fn grid_template<S: taffy::CheapCloneStr>(template: GridTemplate) -> Vec<GridTemplateComponent<S>> {
    match template {
        GridTemplate::None => Vec::new(),
        GridTemplate::Single(track) => vec![GridTemplateComponent::Single(taffy_track(track))],
        GridTemplate::Repeat { count, track } => {
            if count == 0 {
                return Vec::new();
            }
            vec![GridTemplateComponent::Repeat(GridTemplateRepetition {
                count: RepetitionCount::Count(u16::from(count)),
                tracks: vec![taffy_track(track)],
                line_names: Vec::new(),
            })]
        }
    }
}

/// 一个轨道尺寸到 Taffy 尺寸函数。
///
/// 弹性轨道映射为 `minmax(0, Nfr)`：轨道最小为 0，内容不得把等宽轨道撑破；
/// 手工构造的 0 份额按 1 处理，避免除零；负的固定长度按 0 处理，class
/// 词表只产生非负间距 token。
fn taffy_track(track: GridTrack) -> TrackSizingFunction {
    match track {
        GridTrack::Auto => TrackSizingFunction::AUTO,
        GridTrack::MinContent => TrackSizingFunction::MIN_CONTENT,
        GridTrack::MaxContent => TrackSizingFunction::MAX_CONTENT,
        GridTrack::Fixed(points) => TrackSizingFunction::from_length(points.max(0) as f32),
        GridTrack::Fraction(fraction) => TrackSizingFunction {
            min: MinTrackSizingFunction::ZERO,
            max: MaxTrackSizingFunction::from_fr(f64::from(fraction.max(1))),
        },
    }
}

/// 一个轴上的跨度到 Taffy 线放置。
///
/// `Full` 用 CSS 的 `1 / -1` 语义跨过整个显式网格；Taffy 按容器方向把逻辑
/// 线号解析成物理边，因此 RTL 不需要额外镜像。
fn grid_line<S: taffy::CheapCloneStr>(span: GridSpan) -> Line<GridPlacement<S>> {
    match span {
        GridSpan::Tracks(0) => Line {
            start: GridPlacement::Auto,
            end: GridPlacement::Auto,
        },
        GridSpan::Tracks(tracks) => Line {
            start: GridPlacement::Span(tracks),
            end: GridPlacement::Auto,
        },
        GridSpan::Full => Line {
            start: taffy::style_helpers::line(1),
            end: taffy::style_helpers::line(-1),
        },
    }
}

fn line_multiplier(line: LineHeight) -> f32 {
    line.fixed() as f32 / 64.0
}

/// 把环境方向映射到 Taffy 的布局方向。
///
/// Taffy 按节点的 `direction` 反转 flex 行的主轴与 column 的交叉轴，并让
/// `start`/`end` 对齐落在书写方向对应的边；每个节点的样式都携带这份方向，
/// 因此布局不依赖隐式继承。
pub(super) const fn taffy_direction(direction: Direction) -> TaffyDirection {
    match direction {
        Direction::Ltr => TaffyDirection::Ltr,
        Direction::Rtl => TaffyDirection::Rtl,
    }
}

/// 逻辑文本对齐到物理边；显式 left/right 不随方向翻转。
pub(super) const fn physical_text_align(align: TextAlign, direction: Direction) -> TextAlign {
    match align {
        TextAlign::Start if direction.is_rtl() => TextAlign::Right,
        TextAlign::Start => TextAlign::Left,
        TextAlign::End if direction.is_rtl() => TextAlign::Left,
        TextAlign::End => TextAlign::Right,
        TextAlign::Left | TextAlign::Center | TextAlign::Right => align,
    }
}

/// 后端为该元素绘制哪一种内建视觉。
pub(super) fn visual(intrinsic: Intrinsic, element: &SnapshotElement) -> Visual {
    match intrinsic {
        Intrinsic::Text => Visual::Text,
        Intrinsic::Button => Visual::Button {
            pressed: element.pressed(),
        },
        Intrinsic::Checkbox => Visual::Checkbox {
            checked: element.checked().unwrap_or(false),
        },
        Intrinsic::TextInput => Visual::TextInput,
        Intrinsic::Icon => Visual::Icon,
        Intrinsic::Image => Visual::Image,
        Intrinsic::View | Intrinsic::Form | Intrinsic::Overlay => Visual::Container,
    }
}

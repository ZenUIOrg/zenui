//! S03 扩展绘制属性载荷：仅在元素声明非均匀圆角、逐边边框、非实线轮廓、多层/内阴影、
//! 渐变背景、文本阴影/扩展装饰线、控件强调/光标/矢量色或自定义变换原点时按需分配。
//!
//! [`ResolvedStyle`] 保持 `Copy` 零堆分配热路径；本模块通过稀疏 `Option<Arc<PaintVisuals>>`
//! 随节点流转，同时保证 `PaintElement: PartialEq` 与增量 damage 的完整相等性语义。

use std::sync::Arc;

use taffy::prelude::{Layout as TaffyLayout, LengthPercentage as TaffyLP, Style};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundLayers, BackgroundRepeatVal, BlendModeVal, BorderRadii,
    BorderStyleVal, BoxShadowLayer, ClipPathVal, ColorRgba, CompiledCurrentColorExpr,
    ComputedStyle, FilterOp, FixedPercent, FixedPx, ImageRenderingVal, LengthPercentage,
    LengthPercentageOrAuto, ResolveOutput, StandardProperty, TextDecorationLineFlags,
    TextDecorationStyleVal, TextDecorationThicknessVal, TextShadowLayer, TransformBoxVal,
};
use zenui_style::{BorderStyle, Color, Property, TextDecoration};

use crate::layout::geometry::{Point, Rect};

use super::cascade_bridge::should_apply;
use super::style::{LegacyWinners, ResolvedStyle};

/// 预编译的复合 `currentColor` 颜色表达式（如 `color-mix(in srgb, currentColor 50%, white)`），
/// 在绘制期当前文本前景色不同于级联基线 `base_cc` 时零解析直接按 AST 求值。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CurrentColorExpr {
    pub(crate) expr: CompiledCurrentColorExpr,
    pub(crate) base_cc: [u8; 4],
    pub(crate) evaluated: Color,
}

impl CurrentColorExpr {
    pub(crate) fn resolve(
        &self,
        current_color: [u8; 4],
        resolve_color: impl Fn(Color) -> [u8; 4],
    ) -> [u8; 4] {
        if current_color == self.base_cc {
            resolve_color(self.evaluated)
        } else {
            self.expr
                .eval(ColorRgba(current_color))
                .map_or_else(|| resolve_color(self.evaluated), |c| c.0)
        }
    }
}

/// 矢量图标 `fill` / `stroke` 的绘制覆写（区分未声明/直接 `currentColor`、显式 `none`、字面色与复合 `currentColor`）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum IconPaint {
    /// 未声明或直接 `currentColor`：沿用文本前景色 / 调色板默认。
    #[default]
    InheritText,
    /// 显式声明 `fill: none` 或 `stroke: none`：抑制对应路径填充或描边。
    None,
    /// 显式字面颜色（含祖先继承色）。
    Color(Color),
    /// 复合 `currentColor` 表达式（绘制时随动态文本色重算）。
    Expr(Box<CurrentColorExpr>),
}

impl IconPaint {
    pub(crate) fn resolve_with_current(
        &self,
        current_color: [u8; 4],
        resolve_color: impl Fn(Color) -> [u8; 4],
    ) -> Option<[u8; 4]> {
        match self {
            Self::InheritText => Some(current_color),
            Self::None => None,
            Self::Color(c) => Some(resolve_color(*c)),
            Self::Expr(e) => Some(e.resolve(current_color, resolve_color)),
        }
    }
}

/// 可动态追踪 `currentColor` 与复合 `color-mix(..., currentColor)` 表达式的颜色覆写。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum DynamicColorOverride {
    /// 未覆写：沿用宿主基线或调色板默认色。
    #[default]
    Inherit,
    /// 显式解析为符号 `currentColor`：绘制时动态取当前文本前景色。
    CurrentColor,
    /// 显式字面颜色（不依赖 `currentColor`）。
    Literal(Color),
    /// 复合 `currentColor` 表达式（绘制时若文本色变化则重新求值）。
    Expr(Box<CurrentColorExpr>),
}

impl DynamicColorOverride {
    pub(crate) fn resolve_with_current(
        &self,
        current_color: [u8; 4],
        inherit_fallback: impl FnOnce() -> [u8; 4],
        resolve_color: impl Fn(Color) -> [u8; 4],
    ) -> [u8; 4] {
        match self {
            Self::Inherit => inherit_fallback(),
            Self::CurrentColor => current_color,
            Self::Literal(c) => resolve_color(*c),
            Self::Expr(e) => e.resolve(current_color, resolve_color),
        }
    }
}

pub(super) fn dynamic_color_from_computed(
    style: &ComputedStyle,
    prop: StandardProperty,
    evaluated: ColorRgba,
) -> DynamicColorOverride {
    if style.is_direct_current_color(prop) {
        return DynamicColorOverride::CurrentColor;
    }
    if let Some(expr) = style.compiled_current_color_expr(prop) {
        return DynamicColorOverride::Expr(Box::new(CurrentColorExpr {
            expr,
            base_cc: style.text.color.0,
            evaluated: Color::Literal(evaluated.0),
        }));
    }
    DynamicColorOverride::Literal(Color::Literal(evaluated.0))
}

fn icon_paint_from_computed(
    style: &ComputedStyle,
    prop: StandardProperty,
    evaluated: Option<ColorRgba>,
) -> IconPaint {
    let Some(c) = evaluated else {
        return IconPaint::None;
    };
    if style.is_direct_current_color(prop) {
        return IconPaint::InheritText;
    }
    if let Some(expr) = style.compiled_current_color_expr(prop) {
        return IconPaint::Expr(Box::new(CurrentColorExpr {
            expr,
            base_cc: style.text.color.0,
            evaluated: Color::Literal(c.0),
        }));
    }
    IconPaint::Color(Color::Literal(c.0))
}

fn resolved_radius_lp(resolved: &ResolvedStyle) -> LengthPercentage {
    if let Some(lp) = resolved.radius_lp {
        lp
    } else if resolved.radius_full {
        LengthPercentage::Px(FixedPx::MAX_CSS)
    } else {
        LengthPercentage::Px(FixedPx::from_f64_px(f64::from(resolved.radius)))
    }
}

fn write_uniform_radius(resolved: &mut ResolvedStyle, corner: LengthPercentage) {
    match corner {
        LengthPercentage::Px(px) => {
            if px >= FixedPx::MAX_CSS {
                resolved.radius_full = true;
                resolved.radius = 0.0;
                resolved.radius_lp = None;
            } else {
                resolved.radius_full = false;
                resolved.radius = px.to_f32_px().max(0.0);
                resolved.radius_lp = None;
            }
        }
        other => {
            resolved.radius_full = false;
            resolved.radius = 0.0;
            resolved.radius_lp = Some(other);
        }
    }
}

/// 稀疏 S03 扩展绘制属性块（常态全默认时整块为 `None`，零堆分配）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintVisuals {
    /// 逐角或椭圆水平半径（四角不相等或存在 `corner_radii_y` 时有值）。
    pub(crate) corner_radii_x: Option<BorderRadii>,
    /// 椭圆垂直半径（仅在显式声明 `/` 纵轴半径时有值）。
    pub(crate) corner_radii_y: Option<BorderRadii>,
    /// 逐边边框颜色 `[top, right, bottom, left]`；`None` 项表示保留内建控件边框色 `palette.border`（不经由标量 `ResolvedStyle.border_color`）。
    pub(crate) border_colors: Option<[Option<Color>; 4]>,
    /// 逐边边框样式 `[top, right, bottom, left]`（存在非实线或混合样式时有值）。
    pub(crate) border_styles: Option<[BorderStyleVal; 4]>,
    /// 外轮廓线型（默认 `Solid`；`Dashed`/`Dotted`/`Double`/`Groove`/`Ridge`/`Inset`/`Outset`/`Auto`）。
    pub(crate) outline_style: BorderStyleVal,
    /// 多层或含 `inset` 的 `box-shadow` 列表（单层外阴影沿用 `ResolvedStyle.shadow` 零分配路径）。
    pub(crate) box_shadows: Option<Arc<[BoxShadowLayer]>>,
    /// 渐变与多图层背景参数（无渐变且单层全默认时为 `None`）。
    pub(crate) bg_layers: Option<Arc<BackgroundLayers>>,
    /// 单层背景水平定位（`bg_layers.positions_x` 为 `None` 时的标量回落）。
    pub(crate) bg_pos_x: LengthPercentage,
    /// 单层背景垂直定位（`bg_layers.positions_y` 为 `None` 时的标量回落）。
    pub(crate) bg_pos_y: LengthPercentage,
    /// 单层背景平铺模式（`bg_layers.repeats` 为 `None` 时的标量回落）。
    pub(crate) bg_repeat: BackgroundRepeatVal,
    /// 单层背景定位盒（`bg_layers.origins` 为 `None` 时的标量回落）。
    pub(crate) bg_origin: BackgroundBoxVal,
    /// 单层背景裁剪盒（`bg_layers.clips` 为 `None` 时的标量回落）。
    pub(crate) bg_clip: BackgroundBoxVal,
    /// 单层背景混合模式（`bg_layers.blend_modes` 为 `None` 时的标量回落）。
    pub(crate) bg_blend_mode: BlendModeVal,
    /// 文本阴影列表（多层按逆序先底后顶绘制）。
    pub(crate) text_shadows: Option<Arc<[TextShadowLayer]>>,
    /// 扩展文本装饰线位掩码（支持 `underline | overline | line-through` 任意组合）。
    pub(crate) text_decoration_line: Option<TextDecorationLineFlags>,
    /// 元素显式声明 `text-decoration-line: none`（含 `text-decoration: none` 与旧 `no-underline`），
    /// 阻止祖先流内文本装饰继续画过本元素及其后代。
    pub(crate) text_decoration_stop: bool,
    /// 文本装饰线颜色（`Inherit` 表示默认 `currentColor` 沿用文本前景色；`Expr` 保留复合 `currentColor` 模板）。
    pub(crate) text_decoration_color: DynamicColorOverride,
    /// 文本装饰线样式（`Solid`/`Double`/`Dotted`/`Dashed`/`Wavy`）。
    pub(crate) text_decoration_style: TextDecorationStyleVal,
    /// 文本装饰线粗细（`Auto` 按字号 8% 计算，`FromFont` 取字体下划线度量）。
    pub(crate) text_decoration_thickness: TextDecorationThicknessVal,
    /// 下划线垂直偏移量（`Auto` 按字号 10% 计算）。
    pub(crate) text_underline_offset: LengthPercentageOrAuto,
    /// 显式 `caret-color`（`Inherit` 表示 `auto`，跟随输入框有效文本色并回退 `palette.caret`；`CurrentColor` / `Expr` 动态跟随文本前景色）。
    pub(crate) caret_color: DynamicColorOverride,
    /// 显式 `accent-color`（`Inherit` 沿用 `palette.accent`，`CurrentColor` / `Expr` 动态跟随文本前景色）。
    pub(crate) accent_color: DynamicColorOverride,
    /// 矢量图标 `fill` 四态覆写（`InheritText` / `None` / `Color` / `Expr`）。
    pub(crate) fill: IconPaint,
    /// 矢量图标 `stroke` 四态覆写（`InheritText` / `None` / `Color` / `Expr`）。
    pub(crate) stroke: IconPaint,
    /// 位图采样策略（`Pixelated`/`CrispEdges` 切最近邻 `ImageQuality::Low`）。
    pub(crate) image_rendering: ImageRenderingVal,
    /// 显式 `transform-origin`（`None` 表示默认 `50% 50%`）。
    pub(crate) transform_origin: Option<(LengthPercentage, LengthPercentage)>,
    /// 变换参考盒（默认 `ViewBox`，对常规盒等同 `BorderBox`）。
    pub(crate) transform_box: TransformBoxVal,
    /// 类型化 `clip-path`（非 `none` 时创建层叠上下文与裁剪组）。
    pub(crate) clip_path: Option<Arc<ClipPathVal>>,
    /// 类型化 CSS `filter` 操作链（非空时创建层叠上下文与 `fixed` 包含块；含非恒等项时走 WGSL 滤镜管线）。
    pub(crate) filter_ops: Option<Arc<[FilterOp]>>,
    /// `::placeholder` 伪元素在 `<text-input>` 占位态下的文本绘制覆写。
    pub(crate) placeholder_visual: Option<super::pseudo::PlaceholderVisual>,
    /// `::selection` 伪元素在文本选区上的绘制覆写（背景色、前景色、文本阴影与装饰线）。
    pub(crate) selection_visual: Option<super::pseudo::SelectionVisual>,
}

impl Default for PaintVisuals {
    fn default() -> Self {
        Self {
            corner_radii_x: None,
            corner_radii_y: None,
            border_colors: None,
            border_styles: None,
            outline_style: BorderStyleVal::Solid,
            box_shadows: None,
            bg_layers: None,
            bg_pos_x: LengthPercentage::Percent(FixedPercent::ZERO),
            bg_pos_y: LengthPercentage::Percent(FixedPercent::ZERO),
            bg_repeat: BackgroundRepeatVal::Repeat,
            bg_origin: BackgroundBoxVal::PaddingBox,
            bg_clip: BackgroundBoxVal::BorderBox,
            bg_blend_mode: BlendModeVal::Normal,
            text_shadows: None,
            text_decoration_line: None,
            text_decoration_stop: false,
            text_decoration_color: DynamicColorOverride::Inherit,
            text_decoration_style: TextDecorationStyleVal::Solid,
            text_decoration_thickness: TextDecorationThicknessVal::Auto,
            text_underline_offset: LengthPercentageOrAuto::Auto,
            caret_color: DynamicColorOverride::Inherit,
            accent_color: DynamicColorOverride::Inherit,
            fill: IconPaint::InheritText,
            stroke: IconPaint::InheritText,
            image_rendering: ImageRenderingVal::Auto,
            transform_origin: None,
            transform_box: TransformBoxVal::ViewBox,
            clip_path: None,
            filter_ops: None,
            placeholder_visual: None,
            selection_visual: None,
        }
    }
}

impl PaintVisuals {
    /// 当全部 S03 扩展字段均为默认值时返回 `true`，调用方可省去 `Arc` 分配。
    pub(crate) fn is_default(&self) -> bool {
        self.corner_radii_x.is_none()
            && self.corner_radii_y.is_none()
            && self.border_colors.is_none()
            && self.border_styles.is_none()
            && self.outline_style == BorderStyleVal::Solid
            && self.box_shadows.is_none()
            && self.bg_layers.is_none()
            && self.bg_pos_x == LengthPercentage::Percent(FixedPercent::ZERO)
            && self.bg_pos_y == LengthPercentage::Percent(FixedPercent::ZERO)
            && self.bg_repeat == BackgroundRepeatVal::Repeat
            && self.bg_origin == BackgroundBoxVal::PaddingBox
            && self.bg_clip == BackgroundBoxVal::BorderBox
            && self.bg_blend_mode == BlendModeVal::Normal
            && self.text_shadows.is_none()
            && self.text_decoration_line.is_none()
            && !self.text_decoration_stop
            && self.text_decoration_color == DynamicColorOverride::Inherit
            && self.text_decoration_style == TextDecorationStyleVal::Solid
            && self.text_decoration_thickness == TextDecorationThicknessVal::Auto
            && self.text_underline_offset == LengthPercentageOrAuto::Auto
            && self.caret_color == DynamicColorOverride::Inherit
            && self.accent_color == DynamicColorOverride::Inherit
            && self.fill == IconPaint::InheritText
            && self.stroke == IconPaint::InheritText
            && self.image_rendering == ImageRenderingVal::Auto
            && self.transform_origin.is_none()
            && matches!(
                self.transform_box,
                TransformBoxVal::ViewBox | TransformBoxVal::BorderBox
            )
            && self.clip_path.is_none()
            && self.filter_ops.is_none()
            && self.placeholder_visual.is_none()
            && self.selection_visual.is_none()
    }
}

/// 从级联求值输出提取稀疏 [`PaintVisuals`]，并保持与 `resolved` 的单源一致性。
/// 单源叠加四边边框宽度、样式、颜色与四角/椭圆圆角：同步写入 Taffy 布局边框、
/// [`ResolvedStyle`] 标量快路径与 [`PaintVisuals`] 逐边/逐角字段，彻底消除双份 `should_apply` 分叉。
#[allow(clippy::too_many_arguments)]
pub(super) fn overlay_borders_and_radii(
    out: &ResolveOutput,
    has_intrinsic_border: bool,
    legacy_winners: LegacyWinners,
    is_animation_overlay: bool,
    color_applies: bool,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    vis: &mut PaintVisuals,
) {
    use StandardProperty as P;
    let l = &out.style.layout;
    let p = &out.style.paint;

    // 1. 逐边边框宽度与样式（统一冲突列表：旧 `BorderWidth` / `Border{Side}` 位于 utilities 级）。
    let bt_w = should_apply(
        out,
        P::BorderTopWidth,
        legacy_winners,
        &[Property::BorderWidth, Property::BorderTop],
    );
    let bt_s = should_apply(
        out,
        P::BorderTopStyle,
        legacy_winners,
        &[
            Property::BorderStyle,
            Property::BorderWidth,
            Property::BorderTop,
        ],
    );
    let br_w = should_apply(
        out,
        P::BorderRightWidth,
        legacy_winners,
        &[Property::BorderWidth, Property::BorderRight],
    );
    let br_s = should_apply(
        out,
        P::BorderRightStyle,
        legacy_winners,
        &[
            Property::BorderStyle,
            Property::BorderWidth,
            Property::BorderRight,
        ],
    );
    let bb_w = should_apply(
        out,
        P::BorderBottomWidth,
        legacy_winners,
        &[Property::BorderWidth, Property::BorderBottom],
    );
    let bb_s = should_apply(
        out,
        P::BorderBottomStyle,
        legacy_winners,
        &[
            Property::BorderStyle,
            Property::BorderWidth,
            Property::BorderBottom,
        ],
    );
    let bl_w = should_apply(
        out,
        P::BorderLeftWidth,
        legacy_winners,
        &[Property::BorderWidth, Property::BorderLeft],
    );
    let bl_s = should_apply(
        out,
        P::BorderLeftStyle,
        legacy_winners,
        &[
            Property::BorderStyle,
            Property::BorderWidth,
            Property::BorderLeft,
        ],
    );
    let any_legacy_border_w = legacy_winners.contains(Property::BorderWidth)
        || legacy_winners.contains(Property::BorderTop)
        || legacy_winners.contains(Property::BorderRight)
        || legacy_winners.contains(Property::BorderBottom)
        || legacy_winners.contains(Property::BorderLeft);
    let apply_side_width =
        |w_ok: bool, s_ok: bool, side_style: BorderStyleVal, legacy_side: Property| -> bool {
            let suppressed = matches!(side_style, BorderStyleVal::None | BorderStyleVal::Hidden);
            let legacy_has_w = legacy_winners.contains(Property::BorderWidth)
                || legacy_winners.contains(legacy_side);
            w_ok || (s_ok
                && (suppressed || (!is_animation_overlay && !legacy_has_w && !any_legacy_border_w)))
        };
    if apply_side_width(bt_w, bt_s, p.border_style.top, Property::BorderTop) {
        let v = l.border_width.top.to_f32_px().max(0.0);
        style.border.top = TaffyLP::length(v);
        resolved.border_widths[0] = Some(v);
    }
    if apply_side_width(br_w, br_s, p.border_style.right, Property::BorderRight) {
        let v = l.border_width.right.to_f32_px().max(0.0);
        style.border.right = TaffyLP::length(v);
        resolved.border_widths[1] = Some(v);
    }
    if apply_side_width(bb_w, bb_s, p.border_style.bottom, Property::BorderBottom) {
        let v = l.border_width.bottom.to_f32_px().max(0.0);
        style.border.bottom = TaffyLP::length(v);
        resolved.border_widths[2] = Some(v);
    }
    if apply_side_width(bl_w, bl_s, p.border_style.left, Property::BorderLeft) {
        let v = l.border_width.left.to_f32_px().max(0.0);
        style.border.left = TaffyLP::length(v);
        resolved.border_widths[3] = Some(v);
    }

    if bt_s || br_s || bb_s || bl_s {
        let fallback_style = if resolved.border_style == BorderStyle::None {
            BorderStyleVal::None
        } else {
            BorderStyleVal::Solid
        };
        let prev_styles = vis.border_styles.unwrap_or([fallback_style; 4]);
        let styles = [
            if bt_s {
                p.border_style.top
            } else {
                prev_styles[0]
            },
            if br_s {
                p.border_style.right
            } else {
                prev_styles[1]
            },
            if bb_s {
                p.border_style.bottom
            } else {
                prev_styles[2]
            },
            if bl_s {
                p.border_style.left
            } else {
                prev_styles[3]
            },
        ];
        let all_solid = styles.iter().all(|s| *s == BorderStyleVal::Solid);
        let all_hidden = styles
            .iter()
            .all(|s| matches!(s, BorderStyleVal::None | BorderStyleVal::Hidden));
        resolved.border_style = if all_hidden {
            BorderStyle::None
        } else {
            BorderStyle::Solid
        };
        if !all_solid && !all_hidden {
            vis.border_styles = Some(styles);
        } else {
            vis.border_styles = None;
        }
    }

    // 2. 逐边边框颜色与 CSS 初始 `currentColor` 回落（与上方 `bt_w..bl_s` 共享同一批胜出判定）。
    let c_t = should_apply(
        out,
        P::BorderTopColor,
        legacy_winners,
        &[Property::BorderColor],
    );
    let c_r = should_apply(
        out,
        P::BorderRightColor,
        legacy_winners,
        &[Property::BorderColor],
    );
    let c_b = should_apply(
        out,
        P::BorderBottomColor,
        legacy_winners,
        &[Property::BorderColor],
    );
    let c_l = should_apply(
        out,
        P::BorderLeftColor,
        legacy_winners,
        &[Property::BorderColor],
    );
    let any_author_border = [
        (bt_w, P::BorderTopWidth),
        (br_w, P::BorderRightWidth),
        (bb_w, P::BorderBottomWidth),
        (bl_w, P::BorderLeftWidth),
        (bt_s, P::BorderTopStyle),
        (br_s, P::BorderRightStyle),
        (bb_s, P::BorderBottomStyle),
        (bl_s, P::BorderLeftStyle),
    ]
    .into_iter()
    .any(|(applied, prop)| applied && out.written_non_default.contains(prop));
    if c_t || c_r || c_b || c_l {
        let legacy_color = legacy_winners
            .contains(Property::BorderColor)
            .then_some(resolved.border_color)
            .flatten();
        let prev_colors =
            is_animation_overlay.then(|| vis.border_colors.unwrap_or([resolved.border_color; 4]));
        let cascade_default_for_unwritten =
            any_author_border || color_applies || !has_intrinsic_border;
        let pick_c = |applied: bool, prop: P, rgba: [u8; 4], side: usize| {
            if let Some(prev) = prev_colors {
                if !applied || (prev[side].is_none() && out.style.is_direct_current_color(prop)) {
                    return prev[side];
                }
                return Some(Color::Literal(rgba));
            }
            if applied {
                Some(Color::Literal(rgba))
            } else if let Some(lc) = legacy_color {
                Some(lc)
            } else if cascade_default_for_unwritten {
                Some(Color::Literal(rgba))
            } else {
                None
            }
        };
        let colors = [
            pick_c(c_t, P::BorderTopColor, p.border_color.top.0, 0),
            pick_c(c_r, P::BorderRightColor, p.border_color.right.0, 1),
            pick_c(c_b, P::BorderBottomColor, p.border_color.bottom.0, 2),
            pick_c(c_l, P::BorderLeftColor, p.border_color.left.0, 3),
        ];
        let all_same = colors[0] == colors[1] && colors[1] == colors[2] && colors[2] == colors[3];
        if all_same {
            resolved.border_color = colors[0];
            vis.border_colors = None;
        } else {
            vis.border_colors = Some(colors);
        }
    } else if !is_animation_overlay {
        let default_border_w = if has_intrinsic_border { 1.0 } else { 0.0 };
        if !legacy_winners.contains(Property::BorderColor)
            && resolved.border_style != BorderStyle::None
            && resolved
                .border_widths
                .iter()
                .any(|w| w.unwrap_or(default_border_w) > 0.0)
            && (any_author_border || color_applies)
        {
            resolved.border_color = Some(Color::Literal(p.border_color.top.0));
        }
    }

    // 3. 逐角与椭圆圆角（合并旧 `Property::Radius` 到未覆写角，同时作用于 X 与 Y 轴半径）。
    let r_tl = should_apply(
        out,
        P::BorderTopLeftRadius,
        legacy_winners,
        &[Property::Radius],
    );
    let r_tr = should_apply(
        out,
        P::BorderTopRightRadius,
        legacy_winners,
        &[Property::Radius],
    );
    let r_br = should_apply(
        out,
        P::BorderBottomRightRadius,
        legacy_winners,
        &[Property::Radius],
    );
    let r_bl = should_apply(
        out,
        P::BorderBottomLeftRadius,
        legacy_winners,
        &[Property::Radius],
    );
    if r_tl || r_tr || r_br || r_bl {
        let base_r = (is_animation_overlay || legacy_winners.contains(Property::Radius))
            .then(|| resolved_radius_lp(resolved));
        let prev_x = is_animation_overlay.then_some(vis.corner_radii_x).flatten();
        let prev_y = is_animation_overlay
            .then(|| vis.corner_radii_y.or(vis.corner_radii_x))
            .flatten();
        let pick_r = |applied: bool, val: LengthPercentage, prev: Option<LengthPercentage>| {
            if applied {
                val
            } else {
                prev.or(base_r).unwrap_or(val)
            }
        };
        let x_radii = BorderRadii {
            top_left: pick_r(r_tl, p.border_radius.top_left, prev_x.map(|b| b.top_left)),
            top_right: pick_r(r_tr, p.border_radius.top_right, prev_x.map(|b| b.top_right)),
            bottom_right: pick_r(
                r_br,
                p.border_radius.bottom_right,
                prev_x.map(|b| b.bottom_right),
            ),
            bottom_left: pick_r(
                r_bl,
                p.border_radius.bottom_left,
                prev_x.map(|b| b.bottom_left),
            ),
        };
        let y_radii = if is_animation_overlay
            && (p.border_radius_y().is_some() || vis.corner_radii_y.is_some())
        {
            let py = p.border_radius_y().unwrap_or(&p.border_radius);
            let yr = BorderRadii {
                top_left: pick_r(r_tl, py.top_left, prev_y.map(|b| b.top_left)),
                top_right: pick_r(r_tr, py.top_right, prev_y.map(|b| b.top_right)),
                bottom_right: pick_r(r_br, py.bottom_right, prev_y.map(|b| b.bottom_right)),
                bottom_left: pick_r(r_bl, py.bottom_left, prev_y.map(|b| b.bottom_left)),
            };
            (yr != x_radii).then_some(yr)
        } else {
            p.border_radius_y()
                .map(|py| BorderRadii {
                    top_left: pick_r(r_tl, py.top_left, None),
                    top_right: pick_r(r_tr, py.top_right, None),
                    bottom_right: pick_r(r_br, py.bottom_right, None),
                    bottom_left: pick_r(r_bl, py.bottom_left, None),
                })
                .filter(|yr| *yr != x_radii)
        };
        let uniform = y_radii.is_none()
            && x_radii.top_left == x_radii.top_right
            && x_radii.top_right == x_radii.bottom_right
            && x_radii.bottom_right == x_radii.bottom_left;
        if uniform {
            write_uniform_radius(resolved, x_radii.top_left);
            vis.corner_radii_x = None;
            vis.corner_radii_y = None;
        } else {
            vis.corner_radii_x = Some(x_radii);
            vis.corner_radii_y = y_radii;
            // 避免旧路径误将非均匀四角当作统一圆角使用。
            resolved.radius = 0.0;
            resolved.radius_full = false;
            resolved.radius_lp = None;
        }
    }
}

/// 抽取除边框/圆角外的其余 S03 扩展绘制属性（外轮廓线型、多层阴影、渐变背景、文本特效与变换原点）。
pub(super) fn overlay_remaining_paint_visuals(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    resolved: &ResolvedStyle,
    vis: &mut PaintVisuals,
) {
    use StandardProperty as P;
    let p = &out.style.paint;
    let t = &out.style.text;
    let props = &out.style.props;
    let fx = out.style.effects.as_deref();

    // 4. 外轮廓线型
    if should_apply(
        out,
        P::OutlineStyle,
        legacy_winners,
        &[Property::OutlineWidth],
    ) {
        vis.outline_style = if matches!(
            p.outline_style,
            BorderStyleVal::Solid | BorderStyleVal::None | BorderStyleVal::Hidden
        ) {
            BorderStyleVal::Solid
        } else {
            p.outline_style
        };
    }

    // 5. 多层与内阴影 `box-shadow`（忽略 Tailwind 未启用槽位产出的全透明占位层，
    //    让单层可见外阴影留在 `ResolvedStyle.shadow` 零分配且可插值快路径上）。
    if should_apply(out, P::BoxShadow, legacy_winners, &[Property::Shadow]) {
        vis.box_shadows = p.box_shadow.as_ref().and_then(|layers| {
            let visible_count = layers.iter().filter(|l| l.color.0[3] > 0).count();
            let has_visible_inset = layers.iter().any(|l| l.inset && l.color.0[3] > 0);
            (visible_count > 1 || has_visible_inset).then(|| Arc::clone(layers))
        });
    }

    // 6. 渐变与多图层背景
    let bg_img = should_apply(out, P::BackgroundImage, legacy_winners, &[]);
    let bg_sz = should_apply(out, P::BackgroundSize, legacy_winners, &[]);
    let bg_px = should_apply(out, P::BackgroundPositionX, legacy_winners, &[]);
    let bg_py = should_apply(out, P::BackgroundPositionY, legacy_winners, &[]);
    let bg_rep = should_apply(out, P::BackgroundRepeat, legacy_winners, &[]);
    let bg_orig = should_apply(out, P::BackgroundOrigin, legacy_winners, &[]);
    let bg_clip = should_apply(out, P::BackgroundClip, legacy_winners, &[]);
    let bg_blend = should_apply(out, P::BackgroundBlendMode, legacy_winners, &[]);
    if bg_img || bg_sz || bg_px || bg_py || bg_rep || bg_orig || bg_clip || bg_blend {
        vis.bg_layers = p.background_layers().cloned();
        if bg_px {
            vis.bg_pos_x = p.background_position_x;
        }
        if bg_py {
            vis.bg_pos_y = p.background_position_y;
        }
        if bg_rep {
            vis.bg_repeat = p.background_repeat;
        }
        if bg_orig {
            vis.bg_origin = p.background_origin;
        }
        if bg_clip {
            vis.bg_clip = p.background_clip;
        }
        if bg_blend {
            vis.bg_blend_mode = p.background_blend_mode;
        }
    }

    // 7. 文本阴影与扩展文本装饰线
    if should_apply(out, P::TextShadow, legacy_winners, &[]) {
        vis.text_shadows = p
            .text_shadow
            .as_ref()
            .filter(|shadows| !shadows.is_empty())
            .map(Arc::clone);
    }
    if should_apply(
        out,
        P::TextDecorationLine,
        legacy_winners,
        &[Property::TextDecoration],
    ) {
        let flags = t.text_decoration_line;
        let needs_ext = flags.contains(TextDecorationLineFlags::OVERLINE)
            || (flags.contains(TextDecorationLineFlags::UNDERLINE)
                && flags.contains(TextDecorationLineFlags::LINE_THROUGH));
        vis.text_decoration_line = needs_ext.then_some(flags);
        vis.text_decoration_stop = flags == TextDecorationLineFlags::NONE
            && out.written_explicit.contains(P::TextDecorationLine);
    } else if legacy_winners.contains(Property::TextDecoration)
        && resolved.text_decoration() == TextDecoration::None
    {
        vis.text_decoration_stop = true;
    }
    if should_apply(out, P::TextDecorationColor, legacy_winners, &[]) {
        vis.text_decoration_color = if (out.written_non_default.contains(P::TextDecorationColor)
            || out.style.has_current_color_expr(P::TextDecorationColor))
            && !out.style.is_direct_current_color(P::TextDecorationColor)
        {
            dynamic_color_from_computed(&out.style, P::TextDecorationColor, t.text_decoration_color)
        } else {
            DynamicColorOverride::Inherit
        };
    }
    if should_apply(out, P::TextDecorationStyle, legacy_winners, &[]) {
        vis.text_decoration_style = t.text_decoration_style;
    }
    if should_apply(out, P::TextDecorationThickness, legacy_winners, &[]) {
        vis.text_decoration_thickness = t.text_decoration_thickness;
    }
    if should_apply(out, P::TextUnderlineOffset, legacy_winners, &[]) {
        vis.text_underline_offset = t.text_underline_offset;
    }

    // 8. 控件色、矢量图标色与采样策略（`fill`/`stroke` 为可继承属性，直接用 `should_apply`
    //    保留祖先继承色，并完整保留直接与复合 `currentColor` 模板）。
    if should_apply(out, P::CaretColor, legacy_winners, &[]) {
        vis.caret_color = match p.caret_color {
            Some(c) => dynamic_color_from_computed(&out.style, P::CaretColor, c),
            None => DynamicColorOverride::Inherit,
        };
    }
    if should_apply(out, P::AccentColor, legacy_winners, &[]) {
        vis.accent_color = match p.accent_color {
            Some(c) => dynamic_color_from_computed(&out.style, P::AccentColor, c),
            None => DynamicColorOverride::Inherit,
        };
    }
    if should_apply(out, P::Fill, legacy_winners, &[]) {
        vis.fill = icon_paint_from_computed(&out.style, P::Fill, p.fill);
    }
    if should_apply(out, P::Stroke, legacy_winners, &[]) {
        vis.stroke = icon_paint_from_computed(&out.style, P::Stroke, p.stroke);
    }
    if should_apply(out, P::ImageRendering, legacy_winners, &[]) {
        vis.image_rendering = props.image_rendering;
    }

    // 9. `transform-origin`、`transform-box`、`clip-path` 与 `filter`（`fx == None` 时同步复位，防止动画帧残留目标态）
    if should_apply(out, P::TransformOrigin, legacy_winners, &[]) {
        let half = LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0));
        vis.transform_origin = fx
            .and_then(|e| e.transform_origin)
            .filter(|&(ox, oy)| ox != half || oy != half);
    }
    if should_apply(out, P::TransformBox, legacy_winners, &[]) {
        vis.transform_box = fx
            .map(|e| e.transform_box)
            .filter(|tb| !matches!(tb, TransformBoxVal::ViewBox | TransformBoxVal::BorderBox))
            .unwrap_or(TransformBoxVal::ViewBox);
    }
    if should_apply(out, P::ClipPath, legacy_winners, &[]) {
        vis.clip_path = fx.and_then(|e| e.clip_path_val.clone());
    }
    if should_apply(out, P::Filter, legacy_winners, &[]) {
        vis.filter_ops = fx
            .and_then(|e| e.filter_ops.clone())
            .filter(|ops| !ops.is_empty());
    }
}

/// 按显式边框/内边距与 `transform-box` 解析变换参考盒（供当前帧与 L2 目标布局共用）。
pub(crate) fn transform_reference_box_with_insets(
    border_box: Rect,
    border: taffy::Rect<f32>,
    padding: taffy::Rect<f32>,
    visuals: Option<&PaintVisuals>,
) -> Rect {
    match visuals.map_or(TransformBoxVal::ViewBox, |v| v.transform_box) {
        TransformBoxVal::ContentBox | TransformBoxVal::FillBox => Rect::new(
            border_box.x + border.left + padding.left,
            border_box.y + border.top + padding.top,
            (border_box.width - border.left - border.right - padding.left - padding.right).max(0.0),
            (border_box.height - border.top - border.bottom - padding.top - padding.bottom)
                .max(0.0),
        ),
        TransformBoxVal::BorderBox | TransformBoxVal::StrokeBox | TransformBoxVal::ViewBox => {
            border_box
        }
    }
}

/// 按 CSS `transform-box` 解析百分比变换函数与 `transform-origin` 共享的参考盒。
pub(crate) fn transform_reference_box(
    border_box: Rect,
    layout: &TaffyLayout,
    visuals: Option<&PaintVisuals>,
) -> Rect {
    transform_reference_box_with_insets(border_box, layout.border, layout.padding, visuals)
}

/// 按参考盒与 `transform-origin` 计算变换枢轴点（默认参考盒中心 `50% 50%`）。
pub(crate) fn compute_transform_origin(ref_box: Rect, visuals: Option<&PaintVisuals>) -> Point {
    let (ox, oy) = visuals.and_then(|v| v.transform_origin).unwrap_or((
        LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
    ));
    Point::new(
        ref_box.x + ox.resolve_px(ref_box.width),
        ref_box.y + oy.resolve_px(ref_box.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InteractionPaths, Scene, SceneCache, SceneEnv, Viewport};
    use zenui::prelude::*;

    #[test]
    fn current_color_overrides_and_selection_shadow_inheritance() {
        #[component]
        fn CurrentColorScene() -> MountResult<MountPlan> {
            css! {
                .sel-shorthand::selection {
                    text-decoration: underline;
                }
                .sel-longhand::selection {
                    text-decoration-line: overline;
                }
                .sel-shadow-color::selection {
                    color: #ff0000;
                }
            }
            view! {
                <view style="width: 300px; height: 200px">
                    <text
                        aria:label="DecShort"
                        style="text-decoration: underline"
                    >
                        "hello"
                    </text>
                    <text
                        aria:label="DecShortOffset"
                        style="text-decoration: underline; text-underline-offset: 4px"
                    >
                        "hello"
                    </text>
                    <text-input
                        aria:label="SelShort"
                        value="AAAA"
                        class="sel-shorthand"
                        style="width: 100px; height: 32px; text-decoration: underline #00ff00; caret-color: currentColor"
                    />
                    <text-input
                        aria:label="SelLong"
                        value="AAAA"
                        class="sel-longhand"
                        style="width: 100px; height: 32px; text-decoration: underline #00ff00"
                    />
                    <text-input
                        aria:label="SelShadow"
                        value="AAAA"
                        class="sel-shadow-color"
                        style="width: 100px; height: 32px; color: #0000ff; text-shadow: 0px 10px 0px"
                    />
                    <icon
                        aria:label="IconCc"
                        name="check"
                        style="width: 16px; height: 16px; fill: currentColor; stroke: currentColor"
                    />
                </view>
            }
        }

        let mut rt = Runtime::new();
        rt.mount(|| view! { <CurrentColorScene /> }).expect("mount");
        let snap = rt.presentation().expect("snap");
        let mut cache = SceneCache::new();
        let scene = Scene::build_cached(
            &snap,
            Viewport::new(300.0, 200.0, 1.0).expect("vp"),
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("scene");

        let visuals_of = |label: &str| -> &PaintVisuals {
            let id = snap.find_label(label).unwrap().id();
            scene
                .display_list()
                .items
                .iter()
                .find_map(|item| match &item.payload {
                    crate::scene::DisplayPayload::Element { element, .. } if element.id == id => {
                        element.paint_visuals.as_deref()
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} visuals"))
        };

        // 1. `text-decoration: underline` (omitted color -> currentColor) stays zero-alloc & keeps `text_decoration_color == Inherit`.
        let dec_short_id = snap.find_label("DecShort").unwrap().id();
        let dec_short_pv = scene
            .display_list()
            .items
            .iter()
            .find_map(|item| match &item.payload {
                crate::scene::DisplayPayload::Element { element, .. }
                    if element.id == dec_short_id =>
                {
                    element.paint_visuals.as_deref()
                }
                _ => None,
            });
        assert!(
            dec_short_pv.is_none(),
            "plain text-decoration: underline must not allocate PaintVisuals or bake currentColor"
        );
        let dec_short_off = visuals_of("DecShortOffset");
        assert_eq!(
            dec_short_off.text_decoration_color,
            DynamicColorOverride::Inherit,
            "text-decoration: underline with offset must keep text_decoration_color == Inherit"
        );

        // 2. `::selection { text-decoration: underline }` -> `CurrentColor`; `caret-color: currentColor` -> `CurrentColor`.
        let sel_short = visuals_of("SelShort");
        assert_eq!(sel_short.caret_color, DynamicColorOverride::CurrentColor);
        assert_eq!(
            sel_short
                .selection_visual
                .as_ref()
                .expect("SelShort selection")
                .text_decoration_color,
            DynamicColorOverride::CurrentColor
        );

        // 3. `::selection { text-decoration-line: overline }` -> `Inherit` (preserves base `#00ff00`).
        let sel_long = visuals_of("SelLong");
        assert_eq!(
            sel_long
                .selection_visual
                .as_ref()
                .expect("SelLong selection")
                .text_decoration_color,
            DynamicColorOverride::Inherit
        );

        // 4. `::selection { color: #ff0000 }` re-evaluates inherited `currentColor` `text-shadow` to red.
        let sel_shadow = visuals_of("SelShadow");
        let sel_shadows = sel_shadow
            .selection_visual
            .as_ref()
            .expect("SelShadow selection")
            .text_shadows
            .as_ref()
            .expect("re-evaluated inherited text-shadow");
        assert_eq!(
            sel_shadows[0].color,
            zenui_style::cascade::ColorRgba([255, 0, 0, 255])
        );

        // 5. `fill: currentColor` / `stroke: currentColor` keep `IconPaint::InheritText` (zero-alloc default PaintVisuals).
        let icon_cc_id = snap.find_label("IconCc").unwrap().id();
        let icon_cc_pv = scene
            .display_list()
            .items
            .iter()
            .find_map(|item| match &item.payload {
                crate::scene::DisplayPayload::Element { element, .. }
                    if element.id == icon_cc_id =>
                {
                    element.paint_visuals.as_deref()
                }
                _ => None,
            });
        assert!(
            icon_cc_pv.is_none_or(
                |v| v.fill == IconPaint::InheritText && v.stroke == IconPaint::InheritText
            ),
            "fill/stroke: currentColor must resolve to IconPaint::InheritText (not baked BLACK)"
        );
    }

    #[test]
    fn composite_current_color_expr_preserved_on_text_decoration_caret_accent_and_icon() {
        #[component]
        fn CompositeCcScene() -> MountResult<MountPlan> {
            css! {
                .ph-mix::placeholder {
                    color: #ff0000;
                    text-decoration-color: color-mix(in srgb, currentColor 50%, #ffffff);
                }
                .sel-mix::selection {
                    color: #00ff00;
                    text-decoration-color: color-mix(in srgb, currentColor 50%, #ffffff);
                }
            }
            view! {
                <view style="width: 300px; height: 200px">
                    <text-input
                        aria:label="MixInput"
                        value="AAAA"
                        class="ph-mix sel-mix"
                        style="width: 120px; height: 32px; color: #0000ff; text-decoration: underline; text-decoration-color: color-mix(in srgb, currentColor 50%, #ffffff); caret-color: color-mix(in srgb, currentColor 50%, #ffffff); accent-color: color-mix(in srgb, currentColor 50%, #ffffff)"
                    />
                    <icon
                        aria:label="MixIcon"
                        name="check"
                        style="width: 16px; height: 16px; fill: color-mix(in srgb, currentColor 50%, #000000); stroke: color-mix(in srgb, currentColor 50%, #ffffff)"
                    />
                </view>
            }
        }

        let mut rt = Runtime::new();
        rt.mount(|| view! { <CompositeCcScene /> }).expect("mount");
        let snap = rt.presentation().expect("snap");
        let mut cache = SceneCache::new();
        let scene = Scene::build_cached(
            &snap,
            Viewport::new(300.0, 200.0, 1.0).expect("vp"),
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("scene");

        let visuals_of = |label: &str| -> &PaintVisuals {
            let id = snap.find_label(label).unwrap().id();
            scene
                .display_list()
                .items
                .iter()
                .find_map(|item| match &item.payload {
                    crate::scene::DisplayPayload::Element { element, .. } if element.id == id => {
                        element.paint_visuals.as_deref()
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} visuals"))
        };

        let mix_in = visuals_of("MixInput");
        assert!(matches!(
            mix_in.text_decoration_color,
            DynamicColorOverride::Expr(_)
        ));
        assert!(matches!(mix_in.caret_color, DynamicColorOverride::Expr(_)));
        assert!(matches!(mix_in.accent_color, DynamicColorOverride::Expr(_)));
        let resolve_rgba = |c: Color| match c {
            Color::Literal(rgba) => rgba,
            _ => [0, 0, 0, 255],
        };
        assert_eq!(
            mix_in.text_decoration_color.resolve_with_current(
                [255, 0, 0, 255],
                || [0, 0, 0, 255],
                resolve_rgba,
            ),
            [255, 128, 128, 255]
        );
        let ph = mix_in.placeholder_visual.as_ref().expect("placeholder");
        assert!(matches!(
            ph.text_decoration_color,
            DynamicColorOverride::Expr(_)
        ));
        let sel = mix_in.selection_visual.as_ref().expect("selection");
        assert!(matches!(
            sel.text_decoration_color,
            DynamicColorOverride::Expr(_)
        ));

        let mix_ic = visuals_of("MixIcon");
        assert!(matches!(mix_ic.fill, IconPaint::Expr(_)));
        assert!(matches!(mix_ic.stroke, IconPaint::Expr(_)));
        assert_eq!(
            mix_ic
                .fill
                .resolve_with_current([0, 255, 0, 255], resolve_rgba),
            Some([0, 128, 0, 255])
        );
        assert_eq!(
            mix_ic
                .stroke
                .resolve_with_current([0, 0, 255, 255], resolve_rgba),
            Some([128, 128, 255, 255])
        );
    }

    #[test]
    fn forced_colors_paint_visuals_and_legacy_projection_guard() {
        use super::super::cascade_legacy_project::project_legacy_winners_into_computed;
        use zenui::style::parse_class_literal;
        use zenui::view::ClassList;
        use zenui_style::TextDecoration;
        use zenui_style::cascade::{
            CapabilityMatrix, ColorRgba, Environment, Facts, ForcedColorsPref, Inherited,
            InlineDecl, NodeFacts, Resolve, ResolveInput, StyleSet, SystemColorPalette,
            TextDecorationLineFlags, ThemeGeneration, WrittenProperties,
        };

        let env = Environment {
            forced_colors: ForcedColorsPref::Active,
            ..Environment::new()
        };
        let palette = SystemColorPalette::light();
        let facts = Facts::standalone(NodeFacts::new("text").with_class("fc"));

        // 1. `forced-colors: active` 下 `PaintVisuals` 对 `text-decoration-color` / `caret-color` /
        //    `fill` / `stroke` 输出 `CanvasText` 字面色，而非陈旧作者 `color-mix`。
        let decls = InlineDecl::parse_css(
            "color: #ff0000; \
             text-decoration-line: underline; \
             text-decoration-color: color-mix(in srgb, currentColor 50%, #0000ff); \
             caret-color: color-mix(in srgb, currentColor 50%, #0000ff); \
             fill: color-mix(in srgb, currentColor 50%, #0000ff); \
             stroke: color-mix(in srgb, currentColor 50%, #0000ff)",
            CapabilityMatrix::CURRENT,
        )
        .expect("forced visuals inline decls");
        let root_inherited = Inherited::root(&env);
        let input = ResolveInput::new(
            StyleSet::EMPTY,
            &facts,
            &root_inherited,
            &env,
            ThemeGeneration::new(0),
        );
        let out = Resolve::run_with_extra_inline(input, &decls).expect("resolve forced visuals");
        let mut vis = PaintVisuals::default();
        overlay_remaining_paint_visuals(
            &out,
            LegacyWinners::default(),
            &ResolvedStyle::initial(),
            &mut vis,
        );

        let expected = Color::Literal(palette.canvas_text.0);
        assert_eq!(
            vis.text_decoration_color,
            DynamicColorOverride::Literal(expected)
        );
        assert_eq!(vis.caret_color, DynamicColorOverride::Literal(expected));
        assert_eq!(vis.fill, IconPaint::Color(expected));
        assert_eq!(vis.stroke, IconPaint::Color(expected));

        // 2. `forced_auto == true` 时旧 `ClassList` 投影不得以未强制作者背景色覆盖强制 `Canvas`，
        //    同时非颜色属性（如 `underline`）仍正常投影给伪元素 `inherit`。
        let empty_in = ResolveInput::new(
            StyleSet::EMPTY,
            &facts,
            &root_inherited,
            &env,
            ThemeGeneration::new(0),
        );
        let empty_out = Resolve::run_with_written(empty_in).expect("resolve forced empty");
        let (mut primary, mut descendant) = empty_out.into_primary_and_descendant();
        let mut legacy_winners = LegacyWinners::default();
        legacy_winners.insert(Property::Background);
        legacy_winners.insert(Property::TextDecoration);
        let mut resolved = ResolvedStyle::initial();
        resolved.background = Some(Color::Literal([255, 0, 0, 255]));
        resolved.text.decoration = TextDecoration::Underline;
        project_legacy_winners_into_computed(
            WrittenProperties::EMPTY,
            WrittenProperties::EMPTY,
            legacy_winners,
            true,
            &Style::default(),
            &resolved,
            &resolved,
            None,
            &mut primary,
            &mut descendant,
        );
        assert_ne!(
            primary.paint.background_color,
            ColorRgba([255, 0, 0, 255]),
            "forced-colors auto must not overwrite forced Canvas background with legacy red"
        );
        assert_eq!(
            primary.text.text_decoration_line,
            TextDecorationLineFlags::UNDERLINE
        );
        assert_eq!(
            descendant.text.text_decoration_line,
            TextDecorationLineFlags::UNDERLINE
        );

        // 3. 逐角椭圆圆角同步：宿主旧 `rounded-lg` 与内联 `border-top-left-radius: 20px 10px` 共存时，
        //    `::before` 继承左上角保留完整 `20px / 10px` 椭圆半径，右上角保持旧等圆角。
        #[component]
        fn MixedRadiusPseudoScene() -> MountResult<MountPlan> {
            css! {
                text::before {
                    content: "P";
                    border-top-left-radius: inherit;
                    border-top-right-radius: inherit;
                }
            }
            let partial_radius_cls =
                ClassList::from_vec(parse_class_literal("rounded-lg").expect("rounded-lg"));
            view! {
                <text
                    aria:label="MixedRadiusHost"
                    class=partial_radius_cls
                    style="border-top-left-radius: 20px 10px"
                >"Mixed"</text>
            }
        }
        let mut rt = Runtime::new();
        rt.mount(|| view! { <MixedRadiusPseudoScene /> })
            .expect("mount mixed radius");
        let snap = rt.presentation().expect("snap");
        let mut cache = SceneCache::new();
        let sc = Scene::build_cached(
            &snap,
            Viewport::new(300.0, 120.0, 1.0).expect("vp"),
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("scene");
        let mixed_id = snap.find_label("MixedRadiusHost").unwrap().id();
        assert!(
            sc.pseudo_element(mixed_id, crate::PseudoSlot::Before)
                .is_some(),
            "MixedRadiusHost ::before"
        );
        let before_pv = sc
            .display_list()
            .items
            .iter()
            .find_map(|item| match &item.payload {
                crate::scene::DisplayPayload::Element { element, .. }
                    if element.paint_key
                        == crate::scene::PaintKey::Pseudo(mixed_id, crate::PseudoSlot::Before) =>
                {
                    element.paint_visuals.as_deref()
                }
                _ => None,
            })
            .expect("MixedRadiusHost ::before paint visuals");
        let rx = before_pv.corner_radii_x.expect("corner_radii_x");
        let ry = before_pv.corner_radii_y.expect("corner_radii_y");
        assert!(
            (rx.top_left.resolve_px(100.0) - 20.0).abs() < 0.01
                && (ry.top_left.resolve_px(100.0) - 10.0).abs() < 0.01,
            "inline elliptical top-left radius must survive legacy rounded-lg projection on other corners: rx={rx:?} ry={ry:?}"
        );
        assert!(
            (rx.top_right.resolve_px(100.0) - ry.top_right.resolve_px(100.0)).abs() < 0.01
                && rx.top_right.resolve_px(100.0) > 1.0,
            "legacy rounded-lg top-right corner must stay circular: rx={rx:?} ry={ry:?}"
        );
    }

    #[test]
    fn legacy_projection_clears_defeated_companions_and_marks_bucket_c_inherited() {
        use super::super::cascade_legacy_project::project_legacy_winners_into_computed;
        use zenui_style::cascade::{
            BuiltinAnimationVal, CapabilityMatrix, CursorVal, DisplayVal, Environment, Facts,
            FixedMs, Inherited, InlineDecl, NodeFacts, Resolve, ResolveInput, StandardProperty,
            StyleSet, ThemeGeneration, TransitionEasing, TransitionPropertyMask, WrittenProperties,
        };
        use zenui_style::{Cursor, LoopAnimation, Property};

        // 构造带 `-webkit-box`、具名网格线、复杂 `animation` 与 `transition` 的基线 `ComputedStyle`。
        let env = Environment::default();
        let facts = Facts::standalone(NodeFacts::new("view"));
        let root_inherited = Inherited::root(&env);
        let decls = InlineDecl::parse_css(
            "display: -webkit-box; \
             -webkit-box-orient: vertical; \
             grid-template-columns: [sidebar] 130px [main] 70px [end]; \
             grid-auto-columns: 45px; \
             transition: opacity 300ms linear; \
             animation: var(--animate-pulse)",
            CapabilityMatrix::CURRENT,
        )
        .expect("parse decls");
        let out = Resolve::run_with_extra_inline(
            ResolveInput::new(
                StyleSet::EMPTY,
                &facts,
                &root_inherited,
                &env,
                ThemeGeneration::new(0),
            ),
            &decls,
        )
        .expect("resolve components");
        let (mut primary, mut descendant) = out.into_primary_and_descendant();
        assert!(
            primary.display_webkit_box,
            "precondition: -webkit-box active"
        );
        assert!(
            primary
                .grid
                .as_deref()
                .and_then(|g| g.template_column_names_typed.as_ref())
                .is_some(),
            "precondition: named grid lines present"
        );

        let mut winners = LegacyWinners::default();
        for p in [
            Property::Display,
            Property::GridTemplateColumns,
            Property::GridAutoColumns,
            Property::Transition,
            Property::Animation,
            Property::Cursor,
            Property::IconStroke,
            Property::LetterSpacing,
        ] {
            winners.insert(p);
        }
        let leg_style = Style {
            display: taffy::prelude::Display::Flex,
            grid_template_columns: Vec::new(),
            grid_auto_columns: vec![taffy::prelude::auto()],
            ..Style::default()
        };
        let mut leg_resolved = ResolvedStyle::initial();
        leg_resolved.transition = None;
        leg_resolved.animation = LoopAnimation::Spin;
        leg_resolved.icon_stroke = 0.0;
        leg_resolved.text.letter_spacing = zenui_style::LetterSpacing::from_fixed(2);
        let mut final_resolved = leg_resolved;
        final_resolved.text.size = 32.0;

        project_legacy_winners_into_computed(
            WrittenProperties::EMPTY,
            WrittenProperties::EMPTY,
            winners,
            false,
            &leg_style,
            &leg_resolved,
            &final_resolved,
            Some(Cursor::ResizeHorizontal),
            &mut primary,
            &mut descendant,
        );

        // 1. `display_webkit_box` 清零；`grid` 具名线与隐式轨道规范折叠为 `None`。
        assert!(!primary.display_webkit_box);
        assert!(!descendant.display_webkit_box);
        assert_eq!(primary.layout.display, DisplayVal::Flex);
        assert!(primary.grid.is_none());
        assert!(descendant.grid.is_none());

        // 2. `transition-none` 保持 `TransitionPropertyMask::ALL`（仅通过 `0ms` 禁用），且 `animate-spin` 完整同步 8 长手。
        let eff = primary.effects.as_deref().expect("effects");
        assert_eq!(eff.transition_duration, FixedMs::ZERO);
        assert_eq!(eff.transition_property_mask, TransitionPropertyMask::ALL);
        assert_eq!(eff.builtin_animation, BuiltinAnimationVal::Spin);
        assert_eq!(eff.animation_name.as_deref(), Some("spin"));
        assert_eq!(eff.animation_duration, FixedMs::from_f64_ms(1000.0));
        assert_eq!(eff.animation_easing, Some(TransitionEasing::LINEAR));
        assert_eq!(eff.animation_timing_function.as_deref(), Some("linear"));
        assert_eq!(eff.animation_iteration_count.as_deref(), Some("infinite"));
        assert_eq!(eff.animation_delay, FixedMs::ZERO);
        assert_eq!(eff.animation_direction, None);
        assert_eq!(eff.animation_fill_mode, None);
        assert_eq!(eff.animation_play_state, None);

        // 3. Bucket C 光标严格区分 `ColResize`/`RowResize` 并仅在 `primary` 登记 `written_inherited`（`descendant` 零泄漏）。
        assert_eq!(primary.props.cursor, CursorVal::ColResize);
        assert_eq!(descendant.props.cursor, CursorVal::Auto);
        let p_child_inherited = Inherited::from_parent(&primary);
        let d_child_inherited = Inherited::from_parent(&descendant);
        let p_out = Resolve::run_with_written(ResolveInput::new(
            StyleSet::EMPTY,
            &facts,
            &p_child_inherited,
            &env,
            ThemeGeneration::new(0),
        ))
        .expect("resolve pseudo child from primary");
        let d_out = Resolve::run_with_written(ResolveInput::new(
            StyleSet::EMPTY,
            &facts,
            &d_child_inherited,
            &env,
            ThemeGeneration::new(0),
        ))
        .expect("resolve regular child from descendant");
        for sp in [
            StandardProperty::Cursor,
            StandardProperty::StrokeWidth,
            StandardProperty::LetterSpacing,
        ] {
            assert!(
                p_out.written.contains(sp),
                "pseudo/child inheriting from primary must receive {sp:?} in written"
            );
            assert!(
                !d_out.written.contains(sp),
                "regular child inheriting from descendant must isolate {sp:?}"
            );
        }

        // 4. `ResizeVertical` 映射为 `RowResize`（防 `ColResize`/`RowResize` 互换）。
        let mut v_primary = primary.clone();
        let mut v_descendant = descendant.clone();
        let mut cur_only = LegacyWinners::default();
        cur_only.insert(Property::Cursor);
        project_legacy_winners_into_computed(
            WrittenProperties::EMPTY,
            WrittenProperties::EMPTY,
            cur_only,
            false,
            &leg_style,
            &leg_resolved,
            &final_resolved,
            Some(Cursor::ResizeVertical),
            &mut v_primary,
            &mut v_descendant,
        );
        assert_eq!(v_primary.props.cursor, CursorVal::RowResize);
    }
}

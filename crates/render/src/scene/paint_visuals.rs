//! S03 扩展绘制属性载荷：仅在元素声明非均匀圆角、逐边边框、非实线轮廓、多层/内阴影、
//! 渐变背景、文本阴影/扩展装饰线、控件强调/光标/矢量色或自定义变换原点时按需分配。
//!
//! [`ResolvedStyle`] 保持 `Copy` 零堆分配热路径；本模块通过稀疏 `Option<Arc<PaintVisuals>>`
//! 随节点流转，同时保证 `PaintElement: PartialEq` 与增量 damage 的完整相等性语义。

use std::sync::Arc;

use taffy::prelude::{Layout as TaffyLayout, LengthPercentage as TaffyLP, Style};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundLayers, BackgroundRepeatVal, BorderRadii, BorderStyleVal,
    BoxShadowLayer, FixedPercent, FixedPx, ImageRenderingVal, LengthPercentage,
    LengthPercentageOrAuto, ResolveOutput, StandardProperty, TextDecorationLineFlags,
    TextDecorationStyleVal, TextShadowLayer, TransformBoxVal,
};
use zenui_style::{BorderStyle, Color, Property};

use crate::layout::content_box_rect;
use crate::layout::geometry::{Point, Rect};

use super::cascade_bridge::should_apply;
use super::style::{LegacyWinners, ResolvedStyle};

/// 矢量图标 `fill` / `stroke` 的三态绘制覆写（区分未声明、显式 `none` 与显式颜色）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum IconPaint {
    /// 未声明：沿用文本前景色 / 调色板默认。
    #[default]
    InheritText,
    /// 显式声明 `fill: none` 或 `stroke: none`：抑制对应路径填充或描边。
    None,
    /// 显式颜色（含祖先继承色）。
    Color(Color),
}

fn resolved_radius_lp(resolved: &ResolvedStyle) -> LengthPercentage {
    if let Some(lp) = resolved.radius_lp {
        lp
    } else if resolved.radius_full {
        LengthPercentage::Px(FixedPx::from_f64_px(9999.0))
    } else {
        LengthPercentage::Px(FixedPx::from_f64_px(f64::from(resolved.radius)))
    }
}

fn write_uniform_radius(resolved: &mut ResolvedStyle, corner: LengthPercentage) {
    match corner {
        LengthPercentage::Px(px) => {
            let v = px.to_f32_px().max(0.0);
            if v >= 9999.0 {
                resolved.radius_full = true;
                resolved.radius = 0.0;
                resolved.radius_lp = None;
            } else {
                resolved.radius_full = false;
                resolved.radius = v;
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
    /// 文本阴影列表（多层按逆序先底后顶绘制）。
    pub(crate) text_shadows: Option<Arc<[TextShadowLayer]>>,
    /// 扩展文本装饰线位掩码（支持 `underline | overline | line-through` 任意组合）。
    pub(crate) text_decoration_line: Option<TextDecorationLineFlags>,
    /// 显式文本装饰线颜色（`None` 时沿用文本前景色）。
    pub(crate) text_decoration_color: Option<Color>,
    /// 文本装饰线样式（`Solid`/`Double`/`Dotted`/`Dashed`/`Wavy`）。
    pub(crate) text_decoration_style: TextDecorationStyleVal,
    /// 文本装饰线粗细（`Auto` 按字号 8% 计算）。
    pub(crate) text_decoration_thickness: LengthPercentageOrAuto,
    /// 下划线垂直偏移量（`Auto` 按字号 10% 计算）。
    pub(crate) text_underline_offset: LengthPercentageOrAuto,
    /// 显式 `caret-color`（`None` 时沿用 `palette.caret`）。
    pub(crate) caret_color: Option<Color>,
    /// 显式 `accent-color`（`None` 时沿用 `palette.accent`）。
    pub(crate) accent_color: Option<Color>,
    /// 矢量图标 `fill` 三态覆写（`InheritText` / `None` / `Color`）。
    pub(crate) fill: IconPaint,
    /// 矢量图标 `stroke` 三态覆写（`InheritText` / `None` / `Color`）。
    pub(crate) stroke: IconPaint,
    /// 位图采样策略（`Pixelated`/`CrispEdges` 切最近邻 `ImageQuality::Low`）。
    pub(crate) image_rendering: ImageRenderingVal,
    /// 显式 `transform-origin`（`None` 表示默认 `50% 50%`）。
    pub(crate) transform_origin: Option<(LengthPercentage, LengthPercentage)>,
    /// 变换参考盒（默认 `ViewBox`，对常规盒等同 `BorderBox`）。
    pub(crate) transform_box: TransformBoxVal,
    /// `::placeholder` 伪元素在 `<text-input>` 占位态下的文本绘制覆写。
    pub(crate) placeholder_visual: Option<super::pseudo::PlaceholderVisual>,
    /// `::selection` 伪元素显式背景色（`None` 时沿用 `palette.selection`）。
    pub(crate) selection_bg: Option<Color>,
    /// `::selection` 伪元素显式文本前景色（`None` 时沿用正常文本色）。
    pub(crate) selection_fg: Option<Color>,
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
            text_shadows: None,
            text_decoration_line: None,
            text_decoration_color: None,
            text_decoration_style: TextDecorationStyleVal::Solid,
            text_decoration_thickness: LengthPercentageOrAuto::Auto,
            text_underline_offset: LengthPercentageOrAuto::Auto,
            caret_color: None,
            accent_color: None,
            fill: IconPaint::InheritText,
            stroke: IconPaint::InheritText,
            image_rendering: ImageRenderingVal::Auto,
            transform_origin: None,
            transform_box: TransformBoxVal::ViewBox,
            placeholder_visual: None,
            selection_bg: None,
            selection_fg: None,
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
            && self.text_shadows.is_none()
            && self.text_decoration_line.is_none()
            && self.text_decoration_color.is_none()
            && self.text_decoration_style == TextDecorationStyleVal::Solid
            && self.text_decoration_thickness == LengthPercentageOrAuto::Auto
            && self.text_underline_offset == LengthPercentageOrAuto::Auto
            && self.caret_color.is_none()
            && self.accent_color.is_none()
            && self.fill == IconPaint::InheritText
            && self.stroke == IconPaint::InheritText
            && self.image_rendering == ImageRenderingVal::Auto
            && self.transform_origin.is_none()
            && matches!(
                self.transform_box,
                TransformBoxVal::ViewBox | TransformBoxVal::BorderBox
            )
            && self.placeholder_visual.is_none()
            && self.selection_bg.is_none()
            && self.selection_fg.is_none()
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
            w_ok || (s_ok && (suppressed || (!legacy_has_w && !any_legacy_border_w)))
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
        let styles = [
            if bt_s {
                p.border_style.top
            } else {
                fallback_style
            },
            if br_s {
                p.border_style.right
            } else {
                fallback_style
            },
            if bb_s {
                p.border_style.bottom
            } else {
                fallback_style
            },
            if bl_s {
                p.border_style.left
            } else {
                fallback_style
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
        let cascade_default_for_unwritten =
            any_author_border || color_applies || !has_intrinsic_border;
        let pick_c = |applied: bool, rgba: [u8; 4]| {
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
            pick_c(c_t, p.border_color.top.0),
            pick_c(c_r, p.border_color.right.0),
            pick_c(c_b, p.border_color.bottom.0),
            pick_c(c_l, p.border_color.left.0),
        ];
        let all_same = colors[0] == colors[1] && colors[1] == colors[2] && colors[2] == colors[3];
        if all_same {
            resolved.border_color = colors[0];
        } else {
            vis.border_colors = Some(colors);
        }
    } else {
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
        let legacy_r = legacy_winners
            .contains(Property::Radius)
            .then(|| resolved_radius_lp(resolved));
        let pick_r = |applied: bool, val: LengthPercentage| {
            if applied {
                val
            } else {
                legacy_r.unwrap_or(val)
            }
        };
        let x_radii = BorderRadii {
            top_left: pick_r(r_tl, p.border_radius.top_left),
            top_right: pick_r(r_tr, p.border_radius.top_right),
            bottom_right: pick_r(r_br, p.border_radius.bottom_right),
            bottom_left: pick_r(r_bl, p.border_radius.bottom_left),
        };
        let y_radii = p
            .border_radius_y()
            .map(|py| BorderRadii {
                top_left: pick_r(r_tl, py.top_left),
                top_right: pick_r(r_tr, py.top_right),
                bottom_right: pick_r(r_br, py.bottom_right),
                bottom_left: pick_r(r_bl, py.bottom_left),
            })
            .filter(|yr| *yr != x_radii);
        let uniform = y_radii.is_none()
            && x_radii.top_left == x_radii.top_right
            && x_radii.top_right == x_radii.bottom_right
            && x_radii.bottom_right == x_radii.bottom_left;
        if uniform {
            write_uniform_radius(resolved, x_radii.top_left);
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
    ) && !matches!(
        p.outline_style,
        BorderStyleVal::Solid | BorderStyleVal::None | BorderStyleVal::Hidden
    ) {
        vis.outline_style = p.outline_style;
    }

    // 5. 多层与内阴影 `box-shadow`（忽略 Tailwind 未启用槽位产出的全透明占位层，
    //    让单层可见外阴影留在 `ResolvedStyle.shadow` 零分配且可插值快路径上）。
    if should_apply(out, P::BoxShadow, legacy_winners, &[Property::Shadow])
        && let Some(layers) = p.box_shadow.as_ref()
    {
        let visible_count = layers.iter().filter(|l| l.color.0[3] > 0).count();
        let has_visible_inset = layers.iter().any(|l| l.inset && l.color.0[3] > 0);
        if visible_count > 1 || has_visible_inset {
            vis.box_shadows = Some(Arc::clone(layers));
        }
    }

    // 6. 渐变与多图层背景
    let bg_img = should_apply(out, P::BackgroundImage, legacy_winners, &[]);
    let bg_sz = should_apply(out, P::BackgroundSize, legacy_winners, &[]);
    let bg_px = should_apply(out, P::BackgroundPositionX, legacy_winners, &[]);
    let bg_py = should_apply(out, P::BackgroundPositionY, legacy_winners, &[]);
    let bg_rep = should_apply(out, P::BackgroundRepeat, legacy_winners, &[]);
    let bg_orig = should_apply(out, P::BackgroundOrigin, legacy_winners, &[]);
    let bg_clip = should_apply(out, P::BackgroundClip, legacy_winners, &[]);
    if bg_img || bg_sz || bg_px || bg_py || bg_rep || bg_orig || bg_clip {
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
    }

    // 7. 文本阴影与扩展文本装饰线
    if should_apply(out, P::TextShadow, legacy_winners, &[])
        && let Some(shadows) = p.text_shadow.as_ref()
        && !shadows.is_empty()
    {
        vis.text_shadows = Some(Arc::clone(shadows));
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
        if needs_ext {
            vis.text_decoration_line = Some(flags);
        }
    }
    if should_apply(out, P::TextDecorationColor, legacy_winners, &[])
        && out.written_non_default.contains(P::TextDecorationColor)
    {
        vis.text_decoration_color = Some(Color::Literal(t.text_decoration_color.0));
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
    //    保留祖先继承色，并以三态 [`IconPaint`] 区分未声明与显式 `none`）。
    if should_apply(out, P::CaretColor, legacy_winners, &[]) {
        vis.caret_color = p.caret_color.map(|c| Color::Literal(c.0));
    }
    if should_apply(out, P::AccentColor, legacy_winners, &[]) {
        vis.accent_color = p.accent_color.map(|c| Color::Literal(c.0));
    }
    if should_apply(out, P::Fill, legacy_winners, &[]) {
        vis.fill = match p.fill {
            Some(c) => IconPaint::Color(Color::Literal(c.0)),
            None => IconPaint::None,
        };
    }
    if should_apply(out, P::Stroke, legacy_winners, &[]) {
        vis.stroke = match p.stroke {
            Some(c) => IconPaint::Color(Color::Literal(c.0)),
            None => IconPaint::None,
        };
    }
    if should_apply(out, P::ImageRendering, legacy_winners, &[]) {
        vis.image_rendering = props.image_rendering;
    }

    // 9. `transform-origin` 与 `transform-box`
    if let Some(fx) = fx {
        if should_apply(out, P::TransformOrigin, legacy_winners, &[])
            && let Some((ox, oy)) = fx.transform_origin
        {
            let half = LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0));
            if ox != half || oy != half {
                vis.transform_origin = Some((ox, oy));
            }
        }
        if should_apply(out, P::TransformBox, legacy_winners, &[])
            && !matches!(
                fx.transform_box,
                TransformBoxVal::ViewBox | TransformBoxVal::BorderBox
            )
        {
            vis.transform_box = fx.transform_box;
        }
    }
}

/// 按 CSS `transform-box` 解析百分比变换函数与 `transform-origin` 共享的参考盒。
pub(crate) fn transform_reference_box(
    border_box: Rect,
    layout: &TaffyLayout,
    visuals: Option<&PaintVisuals>,
) -> Rect {
    match visuals.map_or(TransformBoxVal::ViewBox, |v| v.transform_box) {
        TransformBoxVal::ContentBox | TransformBoxVal::FillBox => {
            content_box_rect(border_box, layout)
        }
        TransformBoxVal::BorderBox | TransformBoxVal::StrokeBox | TransformBoxVal::ViewBox => {
            border_box
        }
    }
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

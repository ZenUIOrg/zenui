//! 元素背景/圆角/边框/2-stop sRGB 线性渐变与解析高斯外阴影的原生 GPU SDF 降级构建器。

use vello_gpu::kurbo::Rect as KurboRect;
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, BlendModeVal, BorderStyleVal, FixedPercent, GradientColorSpace,
    GradientStopColor, GradientStopItem, GradientStopPos, LengthPercentage, LengthPercentageOrAuto,
    LinearGradientDirection,
};

use crate::paint::{CornerRadii, effective_border_widths, resolve_bg_box};
use crate::scene::{DisplayItem, PaintElement, PropertyTrees};

use super::sdf_pipeline::{QuadInstance, ShadowInstance, ShadowKind};
use super::sdf_planner::{
    SdfPayload, circular_phys_radii, intersect_rect4, rgba_to_f32, union_rect4,
};
use super::{RenderPalette, resolve_color};

/// 尝试将元素的背景/圆角/边框/外阴影降级为原生 GPU SDF 实例列表并追加至复用暂存缓冲；
/// 不支持的特性返回 `None` 并无损回滚追加内容，交由 Vello 处理。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_build_element_sdf_backdrop(
    element: &PaintElement,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
    palette: RenderPalette,
    pt: &PropertyTrees,
    item: &DisplayItem,
    shadows_arena: &mut Vec<ShadowInstance>,
    quads_arena: &mut Vec<QuadInstance>,
) -> Option<(SdfPayload, [f32; 4])> {
    let shadow_start = shadows_arena.len();
    let quad_start = quads_arena.len();
    let Some(overall_bounds) = try_build_element_sdf_backdrop_inner(
        element,
        sx,
        sy,
        tx,
        ty,
        clip_phys,
        palette,
        pt,
        item,
        shadows_arena,
        quads_arena,
    ) else {
        shadows_arena.truncate(shadow_start);
        quads_arena.truncate(quad_start);
        return None;
    };
    let shadows = shadow_start..shadows_arena.len();
    let quads = quad_start..quads_arena.len();
    Some((SdfPayload::Element { shadows, quads }, overall_bounds))
}

#[allow(clippy::too_many_arguments)]
fn try_build_element_sdf_backdrop_inner(
    element: &PaintElement,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
    palette: RenderPalette,
    pt: &PropertyTrees,
    item: &DisplayItem,
    shadows: &mut Vec<ShadowInstance>,
    quads: &mut Vec<QuadInstance>,
) -> Option<[f32; 4]> {
    // 带 `backdrop-filter` 的元素回退到 Vello 路径。
    if pt.effects.get(item.effect_id).has_active_backdrop_filter() {
        return None;
    }

    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    let local_rect = KurboRect::new(
        f64::from(element.rect.x),
        f64::from(element.rect.y),
        f64::from(element.rect.right()),
        f64::from(element.rect.bottom()),
    );
    let corners = CornerRadii::resolve(style, visuals, local_rect);
    let phys_radii = circular_phys_radii(corners, sx, sy)?;
    let border_widths = effective_border_widths(element.visual, style, visuals);

    let bx0 = element.rect.x * sx + tx;
    let by0 = element.rect.y * sy + ty;
    let bx1 = element.rect.right() * sx + tx;
    let by1 = element.rect.bottom() * sy + ty;
    let border_bounds = [bx0, by0, bx1, by1];

    // 1. 解析外阴影（拒绝 `inset` 阴影及非等径模糊阴影）。
    let mut overall_bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let uniform_scale = (sx - sy).abs() < 1e-4;

    if let Some(layers) = visuals.and_then(|v| v.box_shadows.as_deref()) {
        for layer in layers.iter().rev() {
            if layer.inset {
                return None;
            }
            let ox = f64::from(layer.offset_x.to_f32_px());
            let oy = f64::from(layer.offset_y.to_f32_px());
            let blur = layer.blur_radius.to_f32_px().max(0.0);
            let spread = f64::from(layer.spread_radius.to_f32_px());
            let rgba = layer.color.0;
            push_outer_shadow_instance(
                local_rect,
                corners,
                border_bounds,
                phys_radii,
                ox,
                oy,
                blur,
                spread,
                rgba,
                sx,
                sy,
                tx,
                ty,
                uniform_scale,
                clip_phys,
                shadows,
                &mut overall_bounds,
            )?;
        }
    } else if let Some(sh) = style.shadow() {
        push_outer_shadow_instance(
            local_rect,
            corners,
            border_bounds,
            phys_radii,
            f64::from(sh.offset_x()),
            f64::from(sh.offset_y()),
            sh.blur().max(0.0),
            f64::from(sh.spread()),
            sh.color(),
            sx,
            sy,
            tx,
            ty,
            uniform_scale,
            clip_phys,
            shadows,
            &mut overall_bounds,
        )?;
    }

    // 2. 校验并提取边框参数（仅接受纯 `Solid` 统一色边框；圆角边框还要求四边等宽，防止内角变椭圆）。
    let has_any_border = border_widths.iter().any(|&w| w > 0.0);
    let mut border_rgba = [0_u8; 4];
    let mut phys_bw = [0.0_f32; 4];
    if has_any_border {
        let styles: [BorderStyleVal; 4] = visuals
            .and_then(|v| v.border_styles)
            .unwrap_or([BorderStyleVal::Solid; 4]);
        let colors: [[u8; 4]; 4] = match visuals.and_then(|v| v.border_colors) {
            Some(per_side) => [
                per_side[0].map_or(palette.border, resolve_color),
                per_side[1].map_or(palette.border, resolve_color),
                per_side[2].map_or(palette.border, resolve_color),
                per_side[3].map_or(palette.border, resolve_color),
            ],
            None => {
                let c = style.border_color().map_or(palette.border, resolve_color);
                [c; 4]
            }
        };
        let mut active_color: Option<[u8; 4]> = None;
        for side in 0..4 {
            if border_widths[side] <= 0.0 || styles[side].suppresses_border_width() {
                continue;
            }
            if !matches!(styles[side], BorderStyleVal::Solid | BorderStyleVal::Auto) {
                return None;
            }
            if let Some(prev) = active_color {
                if prev != colors[side] {
                    return None;
                }
            } else {
                active_color = Some(colors[side]);
            }
        }
        if let Some(c) = active_color
            && c[3] > 0
        {
            phys_bw = [
                border_widths[0] * sy,
                border_widths[1] * sx,
                border_widths[2] * sy,
                border_widths[3] * sx,
            ];
            let has_radius = phys_radii.iter().any(|&r| r > 0.0);
            if has_radius {
                let w0 = phys_bw[0];
                if (phys_bw[1] - w0).abs() > 1e-4
                    || (phys_bw[2] - w0).abs() > 1e-4
                    || (phys_bw[3] - w0).abs() > 1e-4
                {
                    return None;
                }
            }
            border_rgba = c;
        }
    }

    // 3. 解析背景底色与可选单层 2-stop sRGB 线性渐变。
    let layers = visuals.and_then(|v| v.bg_layers.as_deref());
    let images = layers
        .and_then(|l| l.images.as_deref())
        .filter(|s| !s.is_empty());
    let clip_slice = layers
        .and_then(|l| l.clips.as_deref())
        .filter(|s| !s.is_empty());
    let fallback_clip = visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip);
    let bottom_idx = images.map_or(0, |imgs| imgs.len().saturating_sub(1));
    let bottom_clip = clip_slice
        .map(|s| s[bottom_idx % s.len()])
        .unwrap_or(fallback_clip);
    if !matches!(
        bottom_clip,
        BackgroundBoxVal::BorderBox | BackgroundBoxVal::PaddingBox | BackgroundBoxVal::ContentBox
    ) {
        return None;
    }
    if visuals.is_some_and(|v| v.bg_blend_mode != BlendModeVal::Normal) {
        return None;
    }
    if layers
        .and_then(|l| l.blend_modes.as_deref())
        .is_some_and(|m| m.iter().any(|&b| b != BlendModeVal::Normal))
    {
        return None;
    }

    let bg_rgba = style.background().map(resolve_color).filter(|c| c[3] > 0);

    if let Some(imgs) = images {
        if imgs.len() != 1 {
            return None;
        }
        let grad_quad = try_build_linear_gradient_quad(
            &imgs[0],
            layers,
            visuals,
            local_rect,
            border_widths,
            element.padding,
            corners,
            sx,
            sy,
            tx,
            ty,
            clip_phys,
        )?;

        if let Some(bg) = bg_rgba {
            let (bg_r, bg_c) = resolve_bg_box(
                local_rect,
                border_widths,
                element.padding,
                corners,
                bottom_clip,
            );
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let bg_phys_r = circular_phys_radii(bg_c, sx, sy)?;
                let b = [
                    (bg_r.x0 as f32) * sx + tx,
                    (bg_r.y0 as f32) * sy + ty,
                    (bg_r.x1 as f32) * sx + tx,
                    (bg_r.y1 as f32) * sy + ty,
                ];
                quads.push(QuadInstance {
                    bounds: b,
                    clip_rect: clip_phys,
                    radii: bg_phys_r,
                    border_widths: [0.0; 4],
                    bg_color: rgba_to_f32(bg),
                    border_or_bg2: [0.0; 4],
                    extra: [0.0; 4],
                });
                overall_bounds = union_rect4(overall_bounds, intersect_rect4(b, clip_phys));
            }
        }
        overall_bounds = union_rect4(overall_bounds, intersect_rect4(grad_quad.bounds, clip_phys));
        quads.push(grad_quad);
        if border_rgba[3] > 0
            && border_bounds[2] > border_bounds[0]
            && border_bounds[3] > border_bounds[1]
        {
            quads.push(QuadInstance {
                bounds: border_bounds,
                clip_rect: clip_phys,
                radii: phys_radii,
                border_widths: phys_bw,
                bg_color: [0.0; 4],
                border_or_bg2: rgba_to_f32(border_rgba),
                extra: [0.0; 4],
            });
            overall_bounds = union_rect4(overall_bounds, intersect_rect4(border_bounds, clip_phys));
        }
    } else if let Some(bg) = bg_rgba
        && bottom_clip == BackgroundBoxVal::ContentBox
    {
        let (bg_r, bg_c) = resolve_bg_box(
            local_rect,
            border_widths,
            element.padding,
            corners,
            BackgroundBoxVal::ContentBox,
        );
        if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
            let bg_phys_r = circular_phys_radii(bg_c, sx, sy)?;
            let b = [
                (bg_r.x0 as f32) * sx + tx,
                (bg_r.y0 as f32) * sy + ty,
                (bg_r.x1 as f32) * sx + tx,
                (bg_r.y1 as f32) * sy + ty,
            ];
            quads.push(QuadInstance {
                bounds: b,
                clip_rect: clip_phys,
                radii: bg_phys_r,
                border_widths: [0.0; 4],
                bg_color: rgba_to_f32(bg),
                border_or_bg2: [0.0; 4],
                extra: [0.0; 4],
            });
            overall_bounds = union_rect4(overall_bounds, intersect_rect4(b, clip_phys));
        }
        if border_rgba[3] > 0
            && border_bounds[2] > border_bounds[0]
            && border_bounds[3] > border_bounds[1]
        {
            quads.push(QuadInstance {
                bounds: border_bounds,
                clip_rect: clip_phys,
                radii: phys_radii,
                border_widths: phys_bw,
                bg_color: [0.0; 4],
                border_or_bg2: rgba_to_f32(border_rgba),
                extra: [0.0; 4],
            });
            overall_bounds = union_rect4(overall_bounds, intersect_rect4(border_bounds, clip_phys));
        }
    } else if (bg_rgba.is_some() || border_rgba[3] > 0)
        && border_bounds[2] > border_bounds[0]
        && border_bounds[3] > border_bounds[1]
    {
        let mode = if bottom_clip == BackgroundBoxVal::PaddingBox {
            1.0_f32
        } else {
            0.0_f32
        };
        if border_rgba[3] == 0 && bottom_clip == BackgroundBoxVal::PaddingBox {
            let (bg_r, bg_c) = resolve_bg_box(
                local_rect,
                border_widths,
                element.padding,
                corners,
                BackgroundBoxVal::PaddingBox,
            );
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let bg_phys_r = circular_phys_radii(bg_c, sx, sy)?;
                let b = [
                    (bg_r.x0 as f32) * sx + tx,
                    (bg_r.y0 as f32) * sy + ty,
                    (bg_r.x1 as f32) * sx + tx,
                    (bg_r.y1 as f32) * sy + ty,
                ];
                quads.push(QuadInstance {
                    bounds: b,
                    clip_rect: clip_phys,
                    radii: bg_phys_r,
                    border_widths: [0.0; 4],
                    bg_color: rgba_to_f32(bg_rgba.expect("bg present")),
                    border_or_bg2: [0.0; 4],
                    extra: [0.0; 4],
                });
                overall_bounds = union_rect4(overall_bounds, intersect_rect4(b, clip_phys));
            }
        } else {
            quads.push(QuadInstance {
                bounds: border_bounds,
                clip_rect: clip_phys,
                radii: phys_radii,
                border_widths: if border_rgba[3] > 0 {
                    phys_bw
                } else {
                    [0.0; 4]
                },
                bg_color: bg_rgba.map_or([0.0; 4], rgba_to_f32),
                border_or_bg2: rgba_to_f32(border_rgba),
                extra: [mode, 0.0, 0.0, 0.0],
            });
            overall_bounds = union_rect4(overall_bounds, intersect_rect4(border_bounds, clip_phys));
        }
    }

    if overall_bounds[2] <= overall_bounds[0] || overall_bounds[3] <= overall_bounds[1] {
        overall_bounds = [0.0; 4];
    }
    Some(overall_bounds)
}

#[allow(clippy::too_many_arguments)]
fn push_outer_shadow_instance(
    local_rect: KurboRect,
    corners: CornerRadii,
    border_bounds: [f32; 4],
    cutout_radii: [f32; 4],
    ox: f64,
    oy: f64,
    blur: f32,
    spread: f64,
    rgba: [u8; 4],
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    uniform_scale: bool,
    clip_phys: [f32; 4],
    shadows: &mut Vec<ShadowInstance>,
    overall_bounds: &mut [f32; 4],
) -> Option<()> {
    if ox == 0.0 && oy == 0.0 && spread == 0.0 && blur == 0.0 {
        return Some(());
    }
    if rgba[3] == 0 {
        return Some(());
    }
    let shadow_rect = KurboRect::new(
        local_rect.x0 + ox - spread,
        local_rect.y0 + oy - spread,
        local_rect.x1 + ox + spread,
        local_rect.y1 + oy + spread,
    );
    if shadow_rect.width() <= 0.0 || shadow_rect.height() <= 0.0 {
        return Some(());
    }
    let shadow_corners = corners
        .adjust_for_shadow(spread)
        .clamp_overlap(shadow_rect.width(), shadow_rect.height());
    let uniform_r = shadow_corners.uniform_circular()?;
    if blur > 0.0 && !uniform_scale {
        return None;
    }
    let phys_r = if uniform_r > 0.0 {
        if !uniform_scale {
            return None;
        }
        (uniform_r as f32) * sx
    } else {
        0.0
    };
    let sigma_phys = (blur * 0.5) * sx;
    let pad_px = if sigma_phys > 0.0 {
        (sigma_phys * 3.5).ceil() + 2.0
    } else {
        1.0
    };
    let sb = [
        (shadow_rect.x0 as f32) * sx + tx,
        (shadow_rect.y0 as f32) * sy + ty,
        (shadow_rect.x1 as f32) * sx + tx,
        (shadow_rect.y1 as f32) * sy + ty,
    ];
    let padded = [
        sb[0] - pad_px,
        sb[1] - pad_px,
        sb[2] + pad_px,
        sb[3] + pad_px,
    ];
    let (kind, ring_mode) = if sigma_phys > 1e-4 {
        (ShadowKind::Blur, 0.0_f32)
    } else if phys_r <= 1e-6 && cutout_radii.iter().all(|&r| r <= 1e-6) {
        (ShadowKind::Ring, 1.0_f32)
    } else if rounded_rect_contains(sb, [phys_r; 4], border_bounds, cutout_radii)
        || rounded_rect_contains(border_bounds, cutout_radii, sb, [phys_r; 4])
    {
        (ShadowKind::Ring, 0.0_f32)
    } else {
        (ShadowKind::SharpOffset, 0.0_f32)
    };
    *overall_bounds = union_rect4(*overall_bounds, intersect_rect4(padded, clip_phys));
    shadows.push(ShadowInstance {
        kind,
        shadow_bounds: sb,
        clip_rect: clip_phys,
        cutout_bounds: border_bounds,
        cutout_radii,
        color: rgba_to_f32(rgba),
        params: [phys_r, sigma_phys, pad_px, ring_mode],
    });
    Some(())
}

/// 严格充要判定两个轴对齐圆角矩形是否满足集合包含 `inner ⊆ outer`（f64 计算避免边界舍入放宽；
/// 任意 NaN/非有限值一律保守返回 `false`）。
pub(super) fn rounded_rect_contains(
    outer: [f32; 4],
    outer_r: [f32; 4],
    inner: [f32; 4],
    inner_r: [f32; 4],
) -> bool {
    let dl = f64::from(inner[0]) - f64::from(outer[0]);
    let dt = f64::from(inner[1]) - f64::from(outer[1]);
    let dr = f64::from(outer[2]) - f64::from(inner[2]);
    let db = f64::from(outer[3]) - f64::from(inner[3]);
    if !(dl.is_finite()
        && dt.is_finite()
        && dr.is_finite()
        && db.is_finite()
        && dl >= 0.0
        && dt >= 0.0
        && dr >= 0.0
        && db >= 0.0)
    {
        return false;
    }
    let corners = [
        (dl, dt, f64::from(inner_r[0]), f64::from(outer_r[0])),
        (dr, dt, f64::from(inner_r[1]), f64::from(outer_r[1])),
        (dr, db, f64::from(inner_r[2]), f64::from(outer_r[2])),
        (dl, db, f64::from(inner_r[3]), f64::from(outer_r[3])),
    ];
    for (dx, dy, ra, rb) in corners {
        if !(ra.is_finite() && rb.is_finite()) {
            return false;
        }
        if rb > ra {
            let diff = rb - ra;
            let qx = (diff - dx).max(0.0);
            let qy = (diff - dy).max(0.0);
            let lhs = qx * qx + qy * qy;
            let rhs = diff * diff;
            if !lhs.is_finite() || !rhs.is_finite() || lhs > rhs {
                return false;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn try_build_linear_gradient_quad(
    image: &BackgroundImageLayer,
    layers: Option<&zenui_style::cascade::BackgroundLayers>,
    visuals: Option<&crate::scene::PaintVisuals>,
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
) -> Option<QuadInstance> {
    let BackgroundImageLayer::LinearGradient {
        repeating: false,
        direction,
        interpolation,
        stops,
    } = image
    else {
        return None;
    };
    if !matches!(
        interpolation.color_space,
        GradientColorSpace::Default | GradientColorSpace::Srgb
    ) {
        return None;
    }
    if stops.len() != 2 {
        return None;
    }
    let (
        GradientStopItem::ColorStop {
            color: GradientStopColor::Srgb(c0),
            position: p0_opt,
        },
        GradientStopItem::ColorStop {
            color: GradientStopColor::Srgb(c1),
            position: p1_opt,
        },
    ) = (stops[0], stops[1])
    else {
        return None;
    };

    let origin_kind = layers
        .and_then(|l| l.origins.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| visuals.map_or(BackgroundBoxVal::PaddingBox, |v| v.bg_origin));
    let clip_kind = layers
        .and_then(|l| l.clips.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip));
    if !matches!(
        clip_kind,
        BackgroundBoxVal::BorderBox | BackgroundBoxVal::PaddingBox | BackgroundBoxVal::ContentBox
    ) {
        return None;
    }
    let size_spec = layers
        .and_then(|l| l.sizes.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_default();
    let is_full_size = matches!(
        size_spec,
        BackgroundSizeLayer::Cover
            | BackgroundSizeLayer::Contain
            | BackgroundSizeLayer::Explicit(
                LengthPercentageOrAuto::Auto,
                LengthPercentageOrAuto::Auto
            )
    );
    if !is_full_size {
        return None;
    }
    let pos_x = layers
        .and_then(|l| l.positions_x.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
                v.bg_pos_x
            })
        });
    let pos_y = layers
        .and_then(|l| l.positions_y.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
                v.bg_pos_y
            })
        });
    // 满盒渐变的 `background-position` 参考基数恒为 `origin_size - tile_size == 0.0`：
    // 只有对 `0.0` 求值为 0（如 `0%`/`50%`/`100%`/`0px`）时才零偏移；`calc(50% - 50px)` 等含非零长度项回退 Vello。
    if pos_x.resolve_px_f64(0.0).abs() > 1e-6 || pos_y.resolve_px_f64(0.0).abs() > 1e-6 {
        return None;
    }
    let repeat = layers
        .and_then(|l| l.repeats.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            BackgroundRepeatLayer::from_scalar(
                visuals.map_or(zenui_style::cascade::BackgroundRepeatVal::Repeat, |v| {
                    v.bg_repeat
                }),
            )
        });
    if matches!(
        repeat.x,
        BackgroundRepeatAxis::Space | BackgroundRepeatAxis::Round
    ) || matches!(
        repeat.y,
        BackgroundRepeatAxis::Space | BackgroundRepeatAxis::Round
    ) {
        return None;
    }

    let (origin_rect, _) = resolve_bg_box(
        border_rect,
        border_widths,
        padding_widths,
        corners,
        origin_kind,
    );
    let (clip_box, clip_corners) = resolve_bg_box(
        border_rect,
        border_widths,
        padding_widths,
        corners,
        clip_kind,
    );
    if (origin_rect.x0 - clip_box.x0).abs() > 1e-4
        || (origin_rect.y0 - clip_box.y0).abs() > 1e-4
        || (origin_rect.x1 - clip_box.x1).abs() > 1e-4
        || (origin_rect.y1 - clip_box.y1).abs() > 1e-4
    {
        return None;
    }
    let w = origin_rect.width();
    let h = origin_rect.height();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (dx, dy) = resolve_linear_dir_local(*direction, w, h);
    let is_axis_aligned = dx == 0.0 || dy == 0.0;
    if !is_axis_aligned && (sx - sy).abs() > 1e-4 {
        return None;
    }

    let axis_len = w * dx.abs() + h * dy.abs();
    if !axis_len.is_finite() || axis_len <= 1e-4 {
        return None;
    }
    let t0 = match p0_opt {
        None => 0.0,
        Some(GradientStopPos::Length(lp)) => lp.resolve_px_f64(axis_len),
        _ => return None,
    };
    let t1 = match p1_opt {
        None => axis_len,
        Some(GradientStopPos::Length(lp)) => lp.resolve_px_f64(axis_len),
        _ => return None,
    };
    if !t0.is_finite() || !t1.is_finite() || (t1 - t0) <= 1.0 {
        return None;
    }

    let cx = 0.5 * (origin_rect.x0 + origin_rect.x1);
    let cy = 0.5 * (origin_rect.y0 + origin_rect.y1);
    let start_x = cx - dx * 0.5 * axis_len;
    let start_y = cy - dy * 0.5 * axis_len;

    let p0x = (start_x + dx * t0) * f64::from(sx) + f64::from(tx);
    let p0y = (start_y + dy * t0) * f64::from(sy) + f64::from(ty);
    let p1x = (start_x + dx * t1) * f64::from(sx) + f64::from(tx);
    let p1y = (start_y + dy * t1) * f64::from(sy) + f64::from(ty);
    let vx = p1x - p0x;
    let vy = p1y - p0y;
    let len2 = vx * vx + vy * vy;
    if !len2.is_finite() || len2 <= 1.0 {
        return None;
    }
    let gx = vx / len2;
    let gy = vy / len2;
    let s0 = p0x * gx + p0y * gy;

    let grad_radii = circular_phys_radii(clip_corners, sx, sy)?;
    let bounds = [
        (clip_box.x0 as f32) * sx + tx,
        (clip_box.y0 as f32) * sy + ty,
        (clip_box.x1 as f32) * sx + tx,
        (clip_box.y1 as f32) * sy + ty,
    ];
    Some(QuadInstance {
        bounds,
        clip_rect: clip_phys,
        radii: grad_radii,
        border_widths: [0.0; 4],
        bg_color: rgba_to_f32(c0.0),
        border_or_bg2: rgba_to_f32(c1.0),
        extra: [2.0, gx as f32, gy as f32, s0 as f32],
    })
}

fn resolve_linear_dir_local(direction: LinearGradientDirection, w: f64, h: f64) -> (f64, f64) {
    let norm = |x: f64, y: f64| {
        let l = x.hypot(y);
        if l > 0.0 { (x / l, y / l) } else { (0.0, 1.0) }
    };
    match direction {
        LinearGradientDirection::Angle(deg) => {
            let d = deg.to_f64_deg().rem_euclid(360.0);
            if d == 0.0 {
                (0.0, -1.0)
            } else if d == 90.0 {
                (1.0, 0.0)
            } else if d == 180.0 {
                (0.0, 1.0)
            } else if d == 270.0 {
                (-1.0, 0.0)
            } else {
                let rad = d.to_radians();
                (rad.sin(), -rad.cos())
            }
        }
        LinearGradientDirection::ToTop => (0.0, -1.0),
        LinearGradientDirection::ToBottom => (0.0, 1.0),
        LinearGradientDirection::ToLeft => (-1.0, 0.0),
        LinearGradientDirection::ToRight => (1.0, 0.0),
        LinearGradientDirection::ToTopRight => norm(h, -w),
        LinearGradientDirection::ToTopLeft => norm(-h, -w),
        LinearGradientDirection::ToBottomRight => norm(h, w),
        LinearGradientDirection::ToBottomLeft => norm(-h, w),
    }
}

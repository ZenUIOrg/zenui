//! 单色矢量图标着色判定与平台合成器离载图标的纯 CPU 解析光栅化辅助（`#![forbid(unsafe_code)]`）。
//!
//! 本模块不依赖 GPU 后端，供无头场景合成器规划（[`crate::scene`]）与启用 `gpu` 特性后的
//! `SdfMaskAtlas` / `sdf_image` 单源共享完全一致的着色判定与光栅化覆盖率契约。

use vello_common::fearless_simd::Level;
use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, Cap, Join, Shape, Stroke};
use vello_common::peniko::Fill;
use vello_common::strip::{StripAlphaFillSegment, StripFillSegment, visit_strip_fill_segments};
use vello_common::strip_generator::{StripGenerator, StripStorage};

use crate::icon::{ICON_DESIGN_SIZE, IconElement};
use crate::palette::{RenderPalette, resolve_color};
use crate::scene::{IconPaint, PaintVisuals, ResolvedStyle};

/// 经单源图标着色规则解析后的单色矢量图标绘制参数（GPU 图集精灵与合成器离载共用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedIconSpritePaint {
    pub(crate) rgba: [u8; 4],
    pub(crate) fill_explicit: bool,
    pub(crate) stroke_explicit: bool,
    pub(crate) has_fill: bool,
    pub(crate) has_stroke: bool,
}

/// 解析图标的单色精灵着色参数：
/// - `Ok(Some(paint))`：可作为单色矢量精灵光栅化；
/// - `Ok(None)`：全透明无可见像素；
/// - `Err(())`：多色或半透明多路径重叠，须回退 Tier-1。
pub(crate) fn resolve_icon_sprite_paint(
    icon: &IconElement,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
) -> Result<Option<ResolvedIconSpritePaint>, ()> {
    let base_color = style.text_color().map_or(palette.text, resolve_color);
    let fill_override = visuals.map_or(&IconPaint::Unset, |v| &v.fill);
    let stroke_override = visuals.map_or(&IconPaint::Unset, |v| &v.stroke);
    let fill_paint = fill_override.resolve_with_current(base_color, resolve_color);
    let stroke_paint = stroke_override.resolve_with_current(base_color, resolve_color);
    let fill_explicit = !matches!(fill_override, IconPaint::Unset);
    let stroke_explicit = !matches!(stroke_override, IconPaint::Unset);

    let mut active_color: Option<[u8; 4]> = None;
    let mut draw_ops = 0_u32;
    let mut has_fill = false;
    let mut has_stroke = false;
    for path in icon.shape().paths() {
        let should_fill = path.is_filled() || fill_explicit;
        let should_stroke = !path.is_filled() || stroke_explicit;
        if should_fill
            && let Some(fp) = fill_paint
            && fp[3] > 0
        {
            if let Some(prev) = active_color
                && prev != fp
            {
                return Err(());
            }
            active_color = Some(fp);
            has_fill = true;
            draw_ops += 1;
        }
        if should_stroke
            && icon.stroke() > 0.0
            && let Some(sp) = stroke_paint
            && sp[3] > 0
        {
            if let Some(prev) = active_color
                && prev != sp
            {
                return Err(());
            }
            active_color = Some(sp);
            has_stroke = true;
            draw_ops += 1;
        }
    }
    let Some(icon_rgba) = active_color else {
        return Ok(None);
    };
    if draw_ops > 1 && icon_rgba[3] < 255 {
        return Err(());
    }
    Ok(Some(ResolvedIconSpritePaint {
        rgba: icon_rgba,
        fill_explicit,
        stroke_explicit,
        has_fill,
        has_stroke,
    }))
}

#[inline]
fn blend_coverage_src_over(dst: u8, src: u8) -> u8 {
    if src == 0 || dst == 255 {
        return dst;
    }
    if dst == 0 || src == 255 {
        return src;
    }
    let rem = 255_u32 - u32::from(dst);
    let add = (u32::from(src) * rem + 127) / 255;
    (u32::from(dst) + add).min(255) as u8
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn blit_strips_to_plane(
    cpu_pixels: &mut [u8],
    stride: usize,
    storage: &StripStorage,
    dst_x: u16,
    dst_y: u16,
    w: u16,
    h: u16,
    src_over: bool,
) {
    let tile_bounds = RectU16::new(0, 0, w.div_ceil(4), h.div_ceil(4));
    let alphas = &storage.alphas;
    let ox = usize::from(dst_x);
    let oy = usize::from(dst_y);
    let wu = usize::from(w);
    let hu = usize::from(h);

    let mut pixels_ctx: &mut [u8] = cpu_pixels;
    visit_strip_fill_segments(
        &storage.strips,
        tile_bounds,
        &mut pixels_ctx,
        |pixels, seg: StripAlphaFillSegment| {
            let base = seg.alpha_idx as usize;
            let x0 = usize::from(seg.fill.x0());
            let x1 = usize::from(seg.fill.x1());
            let y0 = usize::from(seg.fill.y());
            let cols = x1.saturating_sub(x0);
            for dx in 0..cols {
                let px = x0 + dx;
                if px >= wu {
                    break;
                }
                let col_off = base + dx * 4;
                if col_off + 4 > alphas.len() {
                    break;
                }
                for row in 0..4 {
                    let py = y0 + row;
                    if py >= hu {
                        break;
                    }
                    let cov = alphas[col_off + row];
                    if cov == 0 {
                        continue;
                    }
                    let idx = (oy + py) * stride + (ox + px);
                    pixels[idx] = if src_over {
                        blend_coverage_src_over(pixels[idx], cov)
                    } else {
                        cov
                    };
                }
            }
        },
        |pixels, seg: StripFillSegment| {
            let x0 = usize::from(seg.x0()).min(wu);
            let x1 = usize::from(seg.x1()).min(wu);
            let y0 = usize::from(seg.y()).min(hu);
            let y1 = (usize::from(seg.y()) + 4).min(hu);
            for py in y0..y1 {
                let row_start = (oy + py) * stride + ox;
                pixels[row_start + x0..row_start + x1].fill(255);
            }
        },
    );
}

#[derive(Clone, Copy)]
pub(crate) struct IconTileMetrics {
    pub(crate) design_to_phys: f32,
    pub(crate) min_x: i32,
    pub(crate) min_y: i32,
    pub(crate) w: u16,
    pub(crate) h: u16,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_icon_tile_metrics(
    icon: &IconElement,
    phys_scale: f32,
    fill_explicit: bool,
    stroke_explicit: bool,
    has_fill_paint: bool,
    has_stroke_paint: bool,
    max_dim: u16,
) -> Option<Option<IconTileMetrics>> {
    let icon_scale = icon.scale();
    if !(icon_scale.is_finite() && icon_scale > 0.0 && phys_scale.is_finite() && phys_scale > 0.0) {
        return None;
    }
    let design_to_phys = icon_scale * phys_scale;
    if !(design_to_phys.is_finite() && design_to_phys > 0.0) {
        return None;
    }

    let rect = icon.rect();
    let side = ICON_DESIGN_SIZE * icon_scale;
    let origin_x = rect.x + (rect.width - side) * 0.5;
    let origin_y = rect.y + (rect.height - side) * 0.5;
    let half = icon.stroke_width() * 0.5;
    let clip_x0 = ((rect.x - half) - origin_x) * phys_scale;
    let clip_y0 = ((rect.y - half) - origin_y) * phys_scale;
    let clip_x1 = ((rect.right() + half) - origin_x) * phys_scale;
    let clip_y1 = ((rect.bottom() + half) - origin_y) * phys_scale;
    if !(clip_x0.is_finite() && clip_y0.is_finite() && clip_x1.is_finite() && clip_y1.is_finite()) {
        return None;
    }

    let clip_design_x0 = f64::from(clip_x0 / design_to_phys);
    let clip_design_y0 = f64::from(clip_y0 / design_to_phys);
    let clip_design_x1 = f64::from(clip_x1 / design_to_phys);
    let clip_design_y1 = f64::from(clip_y1 / design_to_phys);
    let half_design = f64::from(icon.stroke()) * 0.5;
    let mut has_any_draw = false;
    for path in icon.shape().paths() {
        let should_fill = path.is_filled() || fill_explicit;
        let should_stroke = !path.is_filled() || stroke_explicit;
        let draw_fill = should_fill && has_fill_paint;
        let draw_stroke = should_stroke && icon.stroke() > 0.0 && has_stroke_paint;
        if !draw_fill && !draw_stroke {
            continue;
        }
        let bez = path.design_bez_path();
        if bez.elements().is_empty() {
            continue;
        }
        let pad = if draw_stroke { half_design } else { 0.0 };
        let bb = bez.bounding_box();
        if !(bb.x0.is_finite() && bb.y0.is_finite() && bb.x1.is_finite() && bb.y1.is_finite()) {
            return None;
        }
        if bb.x0 - pad < clip_design_x0 - 1e-3
            || bb.y0 - pad < clip_design_y0 - 1e-3
            || bb.x1 + pad > clip_design_x1 + 1e-3
            || bb.y1 + pad > clip_design_y1 + 1e-3
        {
            return None;
        }
        has_any_draw = true;
    }
    if !has_any_draw {
        return Some(None);
    }

    let min_x = clip_x0.floor() as i64;
    let min_y = clip_y0.floor() as i64;
    let max_x = clip_x1.ceil() as i64;
    let max_y = clip_y1.ceil() as i64;
    let w_i64 = max_x.saturating_sub(min_x);
    let h_i64 = max_y.saturating_sub(min_y);
    if w_i64 <= 0 || h_i64 <= 0 {
        return Some(None);
    }
    if w_i64 > i64::from(max_dim)
        || h_i64 > i64::from(max_dim)
        || min_x < i64::from(i16::MIN)
        || min_x > i64::from(i16::MAX)
        || min_y < i64::from(i16::MIN)
        || min_y > i64::from(i16::MAX)
    {
        return None;
    }
    Some(Some(IconTileMetrics {
        design_to_phys,
        min_x: min_x as i32,
        min_y: min_y as i32,
        w: w_i64 as u16,
        h: h_i64 as u16,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn rasterize_icon_to_plane(
    icon: &IconElement,
    design_to_phys: f32,
    design_stroke: f32,
    fill_explicit: bool,
    stroke_explicit: bool,
    has_fill_paint: bool,
    has_stroke_paint: bool,
    min_x: i32,
    min_y: i32,
    w: u16,
    h: u16,
    strip_gen: &mut StripGenerator,
    strip_storage: &mut StripStorage,
    plane: &mut [u8],
    plane_stride: usize,
    dst_x: u16,
    dst_y: u16,
) {
    let transform = Affine::translate((-f64::from(min_x), -f64::from(min_y)))
        * Affine::scale(f64::from(design_to_phys));
    let stroke_style = Stroke::new(f64::from(design_stroke))
        .with_caps(Cap::Round)
        .with_join(Join::Round);
    let mut first_op = true;
    for path in icon.shape().paths() {
        let bez = path.design_bez_path();
        if bez.elements().is_empty() {
            continue;
        }
        let should_fill = path.is_filled() || fill_explicit;
        let should_stroke = !path.is_filled() || stroke_explicit;
        if should_fill && has_fill_paint {
            strip_gen.reset(w, h);
            strip_storage.clear();
            strip_gen.generate_filled_path(
                bez.elements().iter().copied(),
                Fill::NonZero,
                transform,
                None,
                strip_storage,
                None,
            );
            blit_strips_to_plane(
                plane,
                plane_stride,
                strip_storage,
                dst_x,
                dst_y,
                w,
                h,
                !first_op,
            );
            first_op = false;
        }
        if should_stroke && design_stroke > 0.0 && has_stroke_paint {
            strip_gen.reset(w, h);
            strip_storage.clear();
            strip_gen.generate_stroked_path(
                bez.elements().iter().copied(),
                &stroke_style,
                transform,
                None,
                strip_storage,
                None,
            );
            blit_strips_to_plane(
                plane,
                plane_stride,
                strip_storage,
                dst_x,
                dst_y,
                w,
                h,
                !first_op,
            );
            first_op = false;
        }
    }
}

/// 校验合成器离载图标是否满足物理瓦片尺寸与轮廓裁剪守卫（单源复用 `SdfMaskAtlas` 判定）。
pub(crate) fn can_rasterize_compositor_icon(
    sprite: &crate::scene::CompositorSpriteSpec,
    max_dim: u16,
) -> Option<bool> {
    compute_icon_tile_metrics(
        &sprite.icon,
        sprite.dpi_scale,
        sprite.fill_explicit,
        sprite.stroke_explicit,
        sprite.has_fill,
        sprite.has_stroke,
        max_dim,
    )
    .map(|opt| opt.is_some())
}

/// 为原生平台合成器（如 DirectComposition）将未旋转 0° 矢量图标光栅化为带 1px 透明保护环的
/// 预乘 `BGRA8` 像素瓦片，覆盖率与着色舍入同源对齐 `SdfMaskAtlas` 与 `sdf_sprite.wgsl`。
pub fn rasterize_compositor_icon_bgra(
    sprite: &crate::scene::CompositorSpriteSpec,
) -> Option<crate::scene::RasterizedCompositorSprite> {
    let metrics = compute_icon_tile_metrics(
        &sprite.icon,
        sprite.dpi_scale,
        sprite.fill_explicit,
        sprite.stroke_explicit,
        sprite.has_fill,
        sprite.has_stroke,
        crate::scene::MAX_COMPOSITOR_SPRITE_DIM,
    )??;
    let pw = usize::from(metrics.w) + 2;
    let ph = usize::from(metrics.h) + 2;
    let mut alpha_plane = vec![0_u8; pw * ph];
    let mut strip_gen = StripGenerator::new(metrics.w, metrics.h, Level::new());
    let mut strip_storage = StripStorage::default();
    let design_stroke = if sprite.icon.stroke() == 0.0 {
        0.0
    } else {
        sprite.icon.stroke()
    };
    rasterize_icon_to_plane(
        &sprite.icon,
        metrics.design_to_phys,
        design_stroke,
        sprite.fill_explicit,
        sprite.stroke_explicit,
        sprite.has_fill,
        sprite.has_stroke,
        metrics.min_x,
        metrics.min_y,
        metrics.w,
        metrics.h,
        &mut strip_gen,
        &mut strip_storage,
        &mut alpha_plane,
        pw,
        1,
        1,
    );

    let [r, g, b, tint_a] = sprite.effective_tint_srgb;
    let mut premul_bgra = vec![0_u8; pw * ph * 4];
    for (i, &cov) in alpha_plane.iter().enumerate() {
        if cov == 0 || tint_a == 0 {
            continue;
        }
        let a_eff = ((u32::from(cov) * u32::from(tint_a) + 127) / 255) as u8;
        if a_eff == 0 {
            continue;
        }
        let off = i * 4;
        premul_bgra[off] = ((u32::from(b) * u32::from(a_eff) + 127) / 255) as u8;
        premul_bgra[off + 1] = ((u32::from(g) * u32::from(a_eff) + 127) / 255) as u8;
        premul_bgra[off + 2] = ((u32::from(r) * u32::from(a_eff) + 127) / 255) as u8;
        premul_bgra[off + 3] = a_eff;
    }

    Some(crate::scene::RasterizedCompositorSprite {
        width: metrics.w,
        height: metrics.h,
        bearing_x: metrics.min_x as i16,
        bearing_y: metrics.min_y as i16,
        premul_bgra,
    })
}

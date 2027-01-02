//! 三泳道矢量图标着色分类、CPU 解析光栅化（Lane 1 `MaskR8` / Lane 2 `ColorRgba8`）与
//! 原生平台合成器离载（DirectComposition）单源辅助（`#![forbid(unsafe_code)]`）。
//!
//! 本模块不依赖 GPU 后端，供无头场景合成器规划（[`crate::scene`]）、Lane 3 矢量回退
//! （`paint::encode`）与启用 `gpu` 特性后的 `SdfMaskAtlas` / `sdf_image` 共享唯一一致的
//! 图层着色、描边外扩（`HAS_MITER` / `HAS_SQUARE_CAP`）、抗锯齿覆盖率与隔离不透明度组
//! 预乘合成契约。

use vello_common::fearless_simd::Level;
use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, Shape, Stroke};
use vello_common::peniko::Fill;
use vello_common::strip::{StripAlphaFillSegment, StripFillSegment, visit_strip_fill_segments};
use vello_common::strip_generator::{StripGenerator, StripStorage};
use zenui_asset::{IconCap, IconFlags, IconJoin, decode_q256_u16, icon_bytecode::MAX_MITER_LIMIT};

use crate::icon::IconElement;
use crate::icon::decode::{DecodedIconLayer, decode_icon_layers, to_kurbo_cap, to_kurbo_join};
use crate::palette::{RenderPalette, resolve_color};
use crate::scene::{IconPaint, PaintVisuals, ResolvedStyle, TintBackdrop};

/// 单条已解析颜色与描边参数的图标绘制操作（Lane 1 / Lane 2 / Lane 3 共用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ResolvedIconDrawOp {
    /// 对应 `decode_icon_layers` 切片中的图层下标。
    pub(crate) layer_idx: usize,
    /// `true` 为填充操作，`false` 为描边操作。
    pub(crate) is_fill: bool,
    /// `true` 为 `even-odd` 填充规则。
    pub(crate) even_odd: bool,
    /// 已乘入图层不透明度的直通 sRGB RGBA8 颜色。
    pub(crate) rgba: [u8; 4],
    /// 描边宽度（设计坐标位表示，仅描边操作有效）。
    pub(crate) stroke_width_bits: u32,
    /// 线帽样式。
    pub(crate) cap: IconCap,
    /// 连接样式。
    pub(crate) join: IconJoin,
    /// 钳位后的尖角上限（设计坐标位表示，`<= 4.0`）。
    pub(crate) miter_limit_bits: u32,
}

impl ResolvedIconDrawOp {
    #[inline]
    pub(crate) fn stroke_width(self) -> f32 {
        f32::from_bits(self.stroke_width_bits)
    }

    #[inline]
    pub(crate) fn miter_limit(self) -> f32 {
        f32::from_bits(self.miter_limit_bits)
    }
}

/// 三泳道图标着色计划（Lane 1 `MaskR8` 或 Lane 2 `ColorRgba8`；空操作直接跳过）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum IconPaintPlan {
    /// 无可见操作（全透明或空字形）。
    Empty,
    /// Lane 1（`MaskR8`，1 B/px）：所有操作同色且单操作或不透明多操作。
    MaskR8 {
        rgba: [u8; 4],
        ops: Vec<ResolvedIconDrawOp>,
    },
    /// Lane 2（`ColorRgba8`，4 B/px）：多色、双色调或半透明多操作，按精确预乘 `SrcOver` 合成。
    ColorRgba8 { ops: Vec<ResolvedIconDrawOp> },
}

impl IconPaintPlan {
    #[cfg(any(feature = "gpu", test))]
    #[inline]
    pub(crate) fn ops(&self) -> &[ResolvedIconDrawOp] {
        match self {
            Self::Empty => &[],
            Self::MaskR8 { ops, .. } | Self::ColorRgba8 { ops } => ops,
        }
    }
}

#[inline]
fn apply_layer_opacity(mut rgba: [u8; 4], layer_opacity: u8) -> [u8; 4] {
    if layer_opacity < 255 {
        rgba[3] = ((u32::from(rgba[3]) * u32::from(layer_opacity) + 127) / 255) as u8;
    }
    rgba
}

/// 单源解析图标全部有效绘制操作（按字节码声明顺序），供 Lane 1/2/3 与 DComp 离载共同消费。
pub(crate) fn resolve_icon_layers_and_ops(
    icon: &IconElement,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
) -> (Vec<DecodedIconLayer>, IconPaintPlan) {
    let layers = decode_icon_layers(icon.glyph().bytecode());
    if layers.is_empty() {
        return (layers, IconPaintPlan::Empty);
    }

    let base_color = style.text_color().map_or(palette.text, resolve_color);
    let fill_override = visuals.map_or(&IconPaint::Unset, |v| &v.fill);
    let stroke_override = visuals.map_or(&IconPaint::Unset, |v| &v.stroke);
    let css_fill_paint = fill_override.resolve_with_current(base_color, resolve_color);
    let css_stroke_paint = stroke_override.resolve_with_current(base_color, resolve_color);
    let fill_explicit = !matches!(fill_override, IconPaint::Unset);
    let stroke_explicit = !matches!(stroke_override, IconPaint::Unset);
    let stroke_width_explicit = icon.stroke_width_explicit();
    let icon_stroke = if icon.stroke() == 0.0 {
        0.0
    } else {
        icon.stroke()
    };

    let mut ops = Vec::with_capacity(layers.len());
    for (layer_idx, layer) in layers.iter().enumerate() {
        if layer.path.elements().is_empty() {
            continue;
        }
        let lp = layer.paint;

        // 1. 填充操作
        let should_fill = lp.fill || fill_explicit;
        if should_fill {
            let resolved_fill = if fill_explicit {
                css_fill_paint
            } else if let Some(fixed) = lp.fill_rgba {
                Some(fixed)
            } else {
                Some(base_color)
            };
            if let Some(fp) = resolved_fill {
                let eff = apply_layer_opacity(fp, lp.fill_opacity);
                if eff[3] > 0 {
                    ops.push(ResolvedIconDrawOp {
                        layer_idx,
                        is_fill: true,
                        even_odd: lp.even_odd,
                        rgba: eff,
                        stroke_width_bits: 0.0_f32.to_bits(),
                        cap: lp.cap,
                        join: lp.join,
                        miter_limit_bits: MAX_MITER_LIMIT.to_bits(),
                    });
                }
            }
        }

        // 2. 描边操作
        let should_stroke = lp.stroke || stroke_explicit;
        if should_stroke {
            let sw = if stroke_width_explicit {
                icon_stroke
            } else if let Some(lw_q256) = lp.stroke_width_q256 {
                decode_q256_u16(lw_q256)
            } else {
                icon_stroke
            };
            if sw > 0.0 {
                let resolved_stroke = if stroke_explicit {
                    css_stroke_paint
                } else if let Some(fixed) = lp.stroke_rgba {
                    Some(fixed)
                } else {
                    Some(base_color)
                };
                if let Some(sp) = resolved_stroke {
                    let eff = apply_layer_opacity(sp, lp.stroke_opacity);
                    if eff[3] > 0 {
                        let miter = decode_q256_u16(lp.miter_limit_q256).min(MAX_MITER_LIMIT);
                        ops.push(ResolvedIconDrawOp {
                            layer_idx,
                            is_fill: false,
                            even_odd: false,
                            rgba: eff,
                            stroke_width_bits: sw.to_bits(),
                            cap: lp.cap,
                            join: lp.join,
                            miter_limit_bits: miter.to_bits(),
                        });
                    }
                }
            }
        }
    }

    if ops.is_empty() {
        return (layers, IconPaintPlan::Empty);
    }

    let first_rgba = ops[0].rgba;
    let same_color = ops.iter().all(|op| op.rgba == first_rgba);
    let can_use_mask_r8 = same_color && (ops.len() == 1 || first_rgba[3] == 255);
    let plan = if can_use_mask_r8 {
        IconPaintPlan::MaskR8 {
            rgba: first_rgba,
            ops,
        }
    } else {
        IconPaintPlan::ColorRgba8 { ops }
    };
    (layers, plan)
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

#[inline]
fn blend_premul_rgba_src_over(dst: &mut [u8; 4], src_rgba: [u8; 4], cov: u8) {
    if cov == 0 || src_rgba[3] == 0 {
        return;
    }
    let sa = ((u32::from(src_rgba[3]) * u32::from(cov) + 127) / 255) as u8;
    if sa == 0 {
        return;
    }
    let sr = ((u32::from(src_rgba[0]) * u32::from(sa) + 127) / 255) as u8;
    let sg = ((u32::from(src_rgba[1]) * u32::from(sa) + 127) / 255) as u8;
    let sb = ((u32::from(src_rgba[2]) * u32::from(sa) + 127) / 255) as u8;
    if sa == 255 || dst[3] == 0 {
        *dst = [sr, sg, sb, sa];
        return;
    }
    let inv = 255_u32 - u32::from(sa);
    dst[0] = (u32::from(sr) + (u32::from(dst[0]) * inv + 127) / 255).min(255) as u8;
    dst[1] = (u32::from(sg) + (u32::from(dst[1]) * inv + 127) / 255).min(255) as u8;
    dst[2] = (u32::from(sb) + (u32::from(dst[2]) * inv + 127) / 255).min(255) as u8;
    dst[3] = (u32::from(sa) + (u32::from(dst[3]) * inv + 127) / 255).min(255) as u8;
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

#[allow(clippy::too_many_arguments)]
fn blit_strips_to_premul_rgba(
    cpu_rgba: &mut [u8],
    stride_px: usize,
    storage: &StripStorage,
    dst_x: u16,
    dst_y: u16,
    w: u16,
    h: u16,
    src_rgba: [u8; 4],
) {
    let tile_bounds = RectU16::new(0, 0, w.div_ceil(4), h.div_ceil(4));
    let alphas = &storage.alphas;
    let ox = usize::from(dst_x);
    let oy = usize::from(dst_y);
    let wu = usize::from(w);
    let hu = usize::from(h);

    let mut pixels_ctx: &mut [u8] = cpu_rgba;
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
                    let off = ((oy + py) * stride_px + (ox + px)) * 4;
                    let mut dst = [
                        pixels[off],
                        pixels[off + 1],
                        pixels[off + 2],
                        pixels[off + 3],
                    ];
                    blend_premul_rgba_src_over(&mut dst, src_rgba, cov);
                    pixels[off..off + 4].copy_from_slice(&dst);
                }
            }
        },
        |pixels, seg: StripFillSegment| {
            let x0 = usize::from(seg.x0()).min(wu);
            let x1 = usize::from(seg.x1()).min(wu);
            let y0 = usize::from(seg.y()).min(hu);
            let y1 = (usize::from(seg.y()) + 4).min(hu);
            for py in y0..y1 {
                for px in x0..x1 {
                    let off = ((oy + py) * stride_px + (ox + px)) * 4;
                    let mut dst = [
                        pixels[off],
                        pixels[off + 1],
                        pixels[off + 2],
                        pixels[off + 3],
                    ];
                    blend_premul_rgba_src_over(&mut dst, src_rgba, 255);
                    pixels[off..off + 4].copy_from_slice(&dst);
                }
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

#[inline]
fn op_stroke_pad_factor(cap: IconCap, join: IconJoin, miter_limit: f32) -> f64 {
    if matches!(join, IconJoin::Miter) {
        f64::from(miter_limit.clamp(1.0, MAX_MITER_LIMIT))
    } else if matches!(cap, IconCap::Square) {
        1.5
    } else {
        1.0
    }
}

/// 按给定光栅化尺度 `design_to_phys` 计算图标物理瓦片与边界裁剪守卫（支持非方形 viewBox、
/// 半倍频程分桶尺度、尖角/方帽外扩倍数与可选水平镜像）。
///
/// 返回：
/// - `None`：超出 `max_dim` 或轮廓超出裁剪盒，需回退 Lane 3 `SparseStrips`；
/// - `Some(None)`：无可见几何；
/// - `Some(Some(metrics))`：可安全落入图集或合成器瓦片。
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_icon_tile_metrics(
    icon: &IconElement,
    layers: &[DecodedIconLayer],
    ops: &[ResolvedIconDrawOp],
    design_to_phys: f32,
    auto_mirror: bool,
    max_dim: u16,
) -> Option<Option<IconTileMetrics>> {
    let icon_scale = icon.scale();
    if !(icon_scale.is_finite()
        && icon_scale > 0.0
        && design_to_phys.is_finite()
        && design_to_phys > 0.0)
    {
        return None;
    }

    let rect = icon.rect();
    let origin = icon.origin();
    let (vb_w, _vb_h) = icon.viewbox_size();
    let pad_logical = icon.stroke_pad_logical();

    // 在 24-unit 设计坐标中表达内容盒裁剪边界，使半倍频程分桶缩放后裁剪范围保持等比一致。
    let clip_design_x0 = f64::from(((rect.x - pad_logical) - origin.x) / icon_scale);
    let clip_design_y0 = f64::from(((rect.y - pad_logical) - origin.y) / icon_scale);
    let clip_design_x1 = f64::from(((rect.right() + pad_logical) - origin.x) / icon_scale);
    let clip_design_y1 = f64::from(((rect.bottom() + pad_logical) - origin.y) / icon_scale);
    if !(clip_design_x0.is_finite()
        && clip_design_y0.is_finite()
        && clip_design_x1.is_finite()
        && clip_design_y1.is_finite())
    {
        return None;
    }

    let mut has_any_draw = false;
    let mut union_x0 = f64::INFINITY;
    let mut union_y0 = f64::INFINITY;
    let mut union_x1 = f64::NEG_INFINITY;
    let mut union_y1 = f64::NEG_INFINITY;
    let vb_w64 = f64::from(vb_w);
    for op in ops {
        let Some(layer) = layers.get(op.layer_idx) else {
            continue;
        };
        if layer.path.elements().is_empty() {
            continue;
        }
        let bb = layer.path.bounding_box();
        if !(bb.x0.is_finite() && bb.y0.is_finite() && bb.x1.is_finite() && bb.y1.is_finite()) {
            return None;
        }
        let (bx0, bx1) = if auto_mirror {
            (vb_w64 - bb.x1, vb_w64 - bb.x0)
        } else {
            (bb.x0, bb.x1)
        };
        let pad = if op.is_fill {
            0.0
        } else {
            let half = f64::from(op.stroke_width()) * 0.5;
            half * op_stroke_pad_factor(op.cap, op.join, op.miter_limit())
        };
        let ox0 = bx0 - pad;
        let oy0 = bb.y0 - pad;
        let ox1 = bx1 + pad;
        let oy1 = bb.y1 + pad;
        if ox0 < clip_design_x0 - 1e-3
            || oy0 < clip_design_y0 - 1e-3
            || ox1 > clip_design_x1 + 1e-3
            || oy1 > clip_design_y1 + 1e-3
        {
            return None;
        }
        union_x0 = union_x0.min(ox0);
        union_y0 = union_y0.min(oy0);
        union_x1 = union_x1.max(ox1);
        union_y1 = union_y1.max(oy1);
        has_any_draw = true;
    }
    if !has_any_draw {
        return Some(None);
    }

    let dtp = f64::from(design_to_phys);
    let min_x = (union_x0 * dtp).floor() as i64;
    let min_y = (union_y0 * dtp).floor() as i64;
    let max_x = (union_x1 * dtp).ceil() as i64;
    let max_y = (union_y1 * dtp).ceil() as i64;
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

#[inline]
fn raster_transform(
    min_x: i32,
    min_y: i32,
    design_to_phys: f32,
    vb_w: f32,
    auto_mirror: bool,
) -> Affine {
    let base = Affine::translate((-f64::from(min_x), -f64::from(min_y)))
        * Affine::scale(f64::from(design_to_phys));
    if auto_mirror {
        base * Affine::translate((f64::from(vb_w), 0.0)) * Affine::scale_non_uniform(-1.0, 1.0)
    } else {
        base
    }
}

/// Lane 1（`MaskR8`）：将单色图标全部操作光栅化到 R8 覆盖率平面。
#[allow(clippy::too_many_arguments)]
pub(crate) fn rasterize_icon_ops_to_plane(
    layers: &[DecodedIconLayer],
    ops: &[ResolvedIconDrawOp],
    design_to_phys: f32,
    vb_w: f32,
    auto_mirror: bool,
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
    let transform = raster_transform(min_x, min_y, design_to_phys, vb_w, auto_mirror);
    let mut first_op = true;
    for op in ops {
        let Some(layer) = layers.get(op.layer_idx) else {
            continue;
        };
        if layer.path.elements().is_empty() {
            continue;
        }
        strip_gen.reset(w, h);
        strip_storage.clear();
        if op.is_fill {
            let fill_rule = if op.even_odd {
                Fill::EvenOdd
            } else {
                Fill::NonZero
            };
            strip_gen.generate_filled_path(
                layer.path.elements().iter().copied(),
                fill_rule,
                transform,
                None,
                strip_storage,
                None,
            );
        } else {
            let stroke_style = Stroke::new(f64::from(op.stroke_width()))
                .with_caps(to_kurbo_cap(op.cap))
                .with_join(to_kurbo_join(op.join))
                .with_miter_limit(f64::from(op.miter_limit()));
            strip_gen.generate_stroked_path(
                layer.path.elements().iter().copied(),
                &stroke_style,
                transform,
                None,
                strip_storage,
                None,
            );
        }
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

/// Lane 2（`ColorRgba8`）：将多色/双色调/半透明多操作图标按精确预乘 `SrcOver` 光栅化到 RGBA8 缓冲。
#[allow(clippy::too_many_arguments)]
pub(crate) fn rasterize_icon_ops_to_premul_rgba(
    layers: &[DecodedIconLayer],
    ops: &[ResolvedIconDrawOp],
    design_to_phys: f32,
    vb_w: f32,
    auto_mirror: bool,
    min_x: i32,
    min_y: i32,
    w: u16,
    h: u16,
    strip_gen: &mut StripGenerator,
    strip_storage: &mut StripStorage,
    rgba_buf: &mut [u8],
    stride_px: usize,
    dst_x: u16,
    dst_y: u16,
) {
    let transform = raster_transform(min_x, min_y, design_to_phys, vb_w, auto_mirror);
    for op in ops {
        let Some(layer) = layers.get(op.layer_idx) else {
            continue;
        };
        if layer.path.elements().is_empty() {
            continue;
        }
        strip_gen.reset(w, h);
        strip_storage.clear();
        if op.is_fill {
            let fill_rule = if op.even_odd {
                Fill::EvenOdd
            } else {
                Fill::NonZero
            };
            strip_gen.generate_filled_path(
                layer.path.elements().iter().copied(),
                fill_rule,
                transform,
                None,
                strip_storage,
                None,
            );
        } else {
            let stroke_style = Stroke::new(f64::from(op.stroke_width()))
                .with_caps(to_kurbo_cap(op.cap))
                .with_join(to_kurbo_join(op.join))
                .with_miter_limit(f64::from(op.miter_limit()));
            strip_gen.generate_stroked_path(
                layer.path.elements().iter().copied(),
                &stroke_style,
                transform,
                None,
                strip_storage,
                None,
            );
        }
        blit_strips_to_premul_rgba(
            rgba_buf,
            stride_px,
            strip_storage,
            dst_x,
            dst_y,
            w,
            h,
            op.rgba,
        );
    }
}

/// 校验合成器离载图标是否满足物理瓦片尺寸与轮廓裁剪守卫（Lane 1 与 Lane 2 共用单源判定）。
pub(crate) fn can_rasterize_compositor_icon(
    sprite: &crate::scene::CompositorSpriteSpec,
    layers: &[DecodedIconLayer],
    max_dim: u16,
) -> Option<bool> {
    let design_to_phys = sprite.icon.scale() * sprite.dpi_scale;
    compute_icon_tile_metrics(
        &sprite.icon,
        layers,
        &sprite.ops,
        design_to_phys,
        sprite.auto_mirror,
        max_dim,
    )
    .map(|opt| opt.is_some())
}

/// 为原生平台合成器（DirectComposition）将未旋转 0° 矢量图标（Lane 1 单色与 Lane 2 多色/双色调/半透明）
/// 光栅化为带 1px 透明保护环的预乘 `BGRA8` 像素瓦片。
///
/// 对单一隔离不透明度组应用逐像素精确预乘恒等式
/// `C_eff,pm = (round(α * S_pm,rgb + (1 - α) * S_a * P_rgb), S_a)`，8 位通道误差 ≤ 1 LSB。
pub fn rasterize_compositor_icon_bgra(
    sprite: &crate::scene::CompositorSpriteSpec,
) -> Option<crate::scene::RasterizedCompositorSprite> {
    let layers = decode_icon_layers(sprite.icon.glyph().bytecode());
    let design_to_phys = sprite.icon.scale() * sprite.dpi_scale;
    let metrics = compute_icon_tile_metrics(
        &sprite.icon,
        &layers,
        &sprite.ops,
        design_to_phys,
        sprite.auto_mirror,
        crate::scene::MAX_COMPOSITOR_SPRITE_DIM,
    )??;
    let (vb_w, _) = sprite.icon.viewbox_size();
    let pw = usize::from(metrics.w) + 2;
    let ph = usize::from(metrics.h) + 2;
    let mut strip_gen = StripGenerator::new(metrics.w, metrics.h, Level::new());
    let mut strip_storage = StripStorage::default();
    let mut premul_bgra = vec![0_u8; pw * ph * 4];

    if let Some(effective_tint) = sprite.mono_effective_tint_srgb {
        // Lane 1 快速路径：先光栅化单色 R8 掩码，再乘有效直通色得到预乘 BGRA8。
        let mut alpha_plane = vec![0_u8; pw * ph];
        rasterize_icon_ops_to_plane(
            &layers,
            &sprite.ops,
            metrics.design_to_phys,
            vb_w,
            sprite.auto_mirror,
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
        let [r, g, b, tint_a] = effective_tint;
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
    } else {
        // Lane 2 路径：先按精确预乘 RGBA8 SrcOver 合成全部图层，再按隔离不透明度恒等式转换为 BGRA8。
        let mut premul_rgba = vec![0_u8; pw * ph * 4];
        rasterize_icon_ops_to_premul_rgba(
            &layers,
            &sprite.ops,
            metrics.design_to_phys,
            vb_w,
            sprite.auto_mirror,
            metrics.min_x,
            metrics.min_y,
            metrics.w,
            metrics.h,
            &mut strip_gen,
            &mut strip_storage,
            &mut premul_rgba,
            pw,
            1,
            1,
        );
        let backdrop = match sprite.tint_backdrop {
            TintBackdrop::None => None,
            TintBackdrop::OpaqueElement(p) | TintBackdrop::RootPalette(p) => Some(p),
        };
        let alpha = sprite.group_alpha.clamp(0.0, 1.0);
        let inv = 1.0 - alpha;
        for i in 0..(pw * ph) {
            let off = i * 4;
            let sa = premul_rgba[off + 3];
            if sa == 0 {
                continue;
            }
            let (er, eg, eb) = if let Some(p) = backdrop {
                let sa_f = f32::from(sa);
                let sa_norm = sa_f / 255.0;
                let mix = |s_pm: u8, p_c: u8| -> u8 {
                    (alpha * f32::from(s_pm) + inv * sa_norm * f32::from(p_c))
                        .round()
                        .clamp(0.0, sa_f) as u8
                };
                (
                    mix(premul_rgba[off], p[0]),
                    mix(premul_rgba[off + 1], p[1]),
                    mix(premul_rgba[off + 2], p[2]),
                )
            } else {
                (premul_rgba[off], premul_rgba[off + 1], premul_rgba[off + 2])
            };
            premul_bgra[off] = eb;
            premul_bgra[off + 1] = eg;
            premul_bgra[off + 2] = er;
            premul_bgra[off + 3] = sa;
        }
    }

    Some(crate::scene::RasterizedCompositorSprite {
        width: metrics.w,
        height: metrics.h,
        bearing_x: metrics.min_x as i16,
        bearing_y: metrics.min_y as i16,
        premul_bgra,
    })
}

#[allow(dead_code)]
const _: () = {
    let _ = IconFlags::HAS_MITER;
};

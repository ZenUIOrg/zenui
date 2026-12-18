//! CSS 背景渐变与多图层背景绘制原语（`linear-gradient`、`radial-gradient`、`conic-gradient`、
//! `repeating-*`、`background-size`、`background-position`、`background-repeat`、`background-origin`、
//! `background-clip` 含 `background-clip: text`）。
//!
//! 全部背景底色与图像图层按 CSS Backgrounds 3 声明逆序在单阶段内统一编码：
//! - 盒裁剪图层直接按各自 `border-box`/`padding-box`/`content-box` 裁剪绘制；
//! - 连续的 `background-clip: text` 图层合批进单次 `vello_gpu` 隔离 `Compose::SrcIn` 字形蒙版层，
//!   既严格维持混合裁剪时的 CSS 图层堆叠顺序，又避免按 tile 重复提交字形。

use std::collections::VecDeque;
use std::f64::consts::PI;

use vello_gpu::color::{AlphaColor, ColorSpaceTag, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, Rect as KurboRect};
use vello_gpu::peniko::{BlendMode, ColorStops, Compose, Extend, Gradient, GradientKind, Mix};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, FixedPercent, LengthPercentage, LengthPercentageOrAuto,
};

use crate::scene::{PaintVisuals, ResolvedStyle};

use super::PaintScale;
use super::gradient_avg::average_conic_tile_2d;
use super::gradient_build::{
    BuiltGradient, LinearAxis, SUBPIXEL_REPEAT_THRESHOLD, TINY_CONIC_MAX_PHASE_ERR,
    build_gradient_paint, compute_tile_average, linearize_tiny_conic_stops, tiny_conic_phase_err,
};
use super::gradient_stops::{
    ResolvedEntry, map_color_space, map_hue_direction, materialize_stops_for_range,
    resolve_author_entries,
};
use super::shape::{CornerRadii, build_rounded_rect_path, inset_rect};
use super::{color, push_self_overflow_clip, with_opacity};

/// 单帧所有背景图层共享的最大 tile 绘制预算，防止多层小尺寸 2D 渐变放大为帧级 CPU/GPU DoS。
pub(super) const MAX_FRAME_BG_TILES: usize = 65_536;
const MAX_LAYER_BG_TILES: usize = 16_384;
const MAX_REPEAT_TILES_PER_AXIS: i64 = 4096;
const MAX_TINY_CONIC_DEPTH: u8 = 12;

enum BgLayerOp<'a> {
    Color {
        rgba: [u8; 4],
        clip: BackgroundBoxVal,
    },
    Image {
        image: &'a BackgroundImageLayer,
        built: BuiltGradient,
        origin_rect: KurboRect,
        primary_tile: KurboRect,
        repeat: BackgroundRepeatLayer,
        clip: BackgroundBoxVal,
    },
}

impl BgLayerOp<'_> {
    const fn clip(&self) -> BackgroundBoxVal {
        match self {
            Self::Color { clip, .. } | Self::Image { clip, .. } => *clip,
        }
    }
}

struct AxisTiles {
    spans: Vec<(f64, f64)>,
    truncated: bool,
    /// 该轴是否严格无缝（`Repeat`/`Round` 或 `gap <= 1e-9` 的 `Space`），避免极小真间隙被 `coverage` 近似吞掉。
    seamless: bool,
    /// `Space` 轴发生预算溢出时用于整带均值回退的覆盖率 `tile_size / step`（其余模式为 `1.0`）。
    coverage: f32,
}

impl AxisTiles {
    fn full(start: f64, len: f64) -> Self {
        Self {
            spans: vec![(start, len)],
            truncated: false,
            seamless: true,
            coverage: 1.0,
        }
    }
}

/// 按 CSS Backgrounds 3 单相从底到顶绘制背景底色与全部背景图像图层（含 `background-clip: text`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_background_layers(
    target: &mut vello_gpu::Scene,
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    bg_color: Option<[u8; 4]>,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    visible_local_clip: Option<KurboRect>,
    paint_scale: PaintScale,
    has_text: bool,
    text_mask_bounds: KurboRect,
    tile_budget: &mut usize,
    mut draw_glyph_mask: impl FnMut(&mut vello_gpu::Scene),
) {
    let opacity = style.opacity();
    let layers = visuals.and_then(|v| v.bg_layers.as_deref());
    let images = layers
        .and_then(|l| l.images.as_deref())
        .filter(|s| !s.is_empty());

    let clip_slice = layers
        .and_then(|l| l.clips.as_deref())
        .filter(|s| !s.is_empty());
    let fallback_clip = visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip);
    // CSS Backgrounds 3：背景底色沿用最底层图像（索引 `N - 1`）经循环取模后的 `background-clip`。
    let bottom_idx = images.map_or(0, |imgs| imgs.len().saturating_sub(1));
    let bottom_clip = clip_slice
        .map(|s| s[bottom_idx % s.len()])
        .unwrap_or(fallback_clip);

    let mut ops: Vec<BgLayerOp> = Vec::with_capacity(images.map_or(1, |s| s.len() + 1));

    // 1. 最底层：背景底色
    if let Some(rgba) = bg_color {
        let tinted = with_opacity(rgba, opacity);
        if tinted[3] > 0 {
            ops.push(BgLayerOp::Color {
                rgba: tinted,
                clip: bottom_clip,
            });
        }
    }

    // 2. 图像层：CSS 多图层按声明逆序（最后一层在最底，索引 0 在最顶）
    if let Some(images) = images {
        let origin_slice = layers
            .and_then(|l| l.origins.as_deref())
            .filter(|s| !s.is_empty());
        let fallback_origin = visuals.map_or(BackgroundBoxVal::PaddingBox, |v| v.bg_origin);
        let size_slice = layers
            .and_then(|l| l.sizes.as_deref())
            .filter(|s| !s.is_empty());
        let pos_x_slice = layers
            .and_then(|l| l.positions_x.as_deref())
            .filter(|s| !s.is_empty());
        let pos_y_slice = layers
            .and_then(|l| l.positions_y.as_deref())
            .filter(|s| !s.is_empty());
        let fallback_pos_x = visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
            v.bg_pos_x
        });
        let fallback_pos_y = visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
            v.bg_pos_y
        });
        let repeat_slice = layers
            .and_then(|l| l.repeats.as_deref())
            .filter(|s| !s.is_empty());
        let fallback_repeat = BackgroundRepeatLayer::from_scalar(
            visuals.map_or(zenui_style::cascade::BackgroundRepeatVal::Repeat, |v| {
                v.bg_repeat
            }),
        );

        for (idx, image) in images.iter().enumerate().rev() {
            if matches!(image, BackgroundImageLayer::None) {
                continue;
            }
            let origin_box_kind = origin_slice
                .map(|s| s[idx % s.len()])
                .unwrap_or(fallback_origin);
            let clip_box_kind = clip_slice
                .map(|s| s[idx % s.len()])
                .unwrap_or(fallback_clip);
            let size_spec = size_slice.map(|s| s[idx % s.len()]).unwrap_or_default();
            let pos_x = pos_x_slice
                .map(|s| s[idx % s.len()])
                .unwrap_or(fallback_pos_x);
            let pos_y = pos_y_slice
                .map(|s| s[idx % s.len()])
                .unwrap_or(fallback_pos_y);
            let repeat = repeat_slice
                .map(|s| s[idx % s.len()])
                .unwrap_or(fallback_repeat);

            let (origin_rect, _) = resolve_bg_box(
                border_rect,
                border_widths,
                padding_widths,
                corners,
                origin_box_kind,
            );
            if origin_rect.width() <= 0.0 || origin_rect.height() <= 0.0 {
                continue;
            }
            let (raw_w, raw_h) = resolve_tile_size(origin_rect, size_spec);
            if raw_w <= 0.0 || raw_h <= 0.0 {
                continue;
            }
            // CSS Backgrounds 3：`round` 相对背景定位盒（`origin_rect`）缩放 tile 尺寸，
            // 且在 `background-position` 与渐变几何求值之前生效，避免后期仿射拉伸扭曲角度。
            let tile_w = if repeat.x == BackgroundRepeatAxis::Round {
                let n = (origin_rect.width() / raw_w).round().max(1.0);
                origin_rect.width() / n
            } else {
                raw_w
            };
            let tile_h = if repeat.y == BackgroundRepeatAxis::Round {
                let n = (origin_rect.height() / raw_h).round().max(1.0);
                origin_rect.height() / n
            } else {
                raw_h
            };
            let tile_x = origin_rect.x0 + resolve_lp_f64(pos_x, origin_rect.width() - tile_w);
            let tile_y = origin_rect.y0 + resolve_lp_f64(pos_y, origin_rect.height() - tile_h);
            let primary_tile = KurboRect::new(tile_x, tile_y, tile_x + tile_w, tile_y + tile_h);

            let Some(built) = build_gradient_paint(
                image,
                primary_tile,
                repeat,
                opacity,
                paint_scale,
                visible_local_clip,
            ) else {
                continue;
            };
            ops.push(BgLayerOp::Image {
                image,
                built,
                origin_rect,
                primary_tile,
                repeat,
                clip: clip_box_kind,
            });
        }
    }

    // 3. 单相从底到顶执行：盒裁剪层直接绘制，连续 `background-clip: text` 层合批进一次 `SrcIn` 字形蒙版层。
    let mut i = 0usize;
    while i < ops.len() {
        if ops[i].clip() == BackgroundBoxVal::Text {
            let start = i;
            while i < ops.len() && ops[i].clip() == BackgroundBoxVal::Text {
                i += 1;
            }
            if !has_text {
                continue;
            }
            let text_cull = visible_local_clip
                .map(|vc| text_mask_bounds.intersect(vc))
                .unwrap_or(text_mask_bounds);
            if text_cull.width() <= 0.0 || text_cull.height() <= 0.0 {
                continue;
            }
            let self_clipped =
                push_self_overflow_clip(target, border_rect, border_widths, corners, style);
            // 隔离图层绘制不透明白色字形蒙版一次，再以 `Compose::SrcIn` 合成全部连续 `text` 背景层。
            target.push_layer(None, None, None, None, None);
            draw_glyph_mask(target);
            target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::SrcIn));
            for op in &ops[start..i] {
                match op {
                    BgLayerOp::Color { rgba, .. } => {
                        target.set_paint(color(*rgba));
                        target.fill_rect(&text_cull);
                    }
                    BgLayerOp::Image {
                        image,
                        built,
                        origin_rect,
                        primary_tile,
                        repeat,
                        ..
                    } => {
                        paint_tiled_image_layer(
                            target,
                            image,
                            built,
                            opacity,
                            *origin_rect,
                            *primary_tile,
                            *repeat,
                            text_cull,
                            paint_scale,
                            tile_budget,
                        );
                    }
                }
            }
            target.pop_layer();
            target.pop_layer();
            if self_clipped.is_some() {
                target.pop_clip();
            }
            continue;
        }

        let op = &ops[i];
        i += 1;
        let (clip_rect, clip_corners) = resolve_bg_box(
            border_rect,
            border_widths,
            padding_widths,
            corners,
            op.clip(),
        );
        if clip_rect.width() <= 0.0 || clip_rect.height() <= 0.0 {
            continue;
        }
        match op {
            BgLayerOp::Color { rgba, .. } => {
                fill_box(target, clip_rect, clip_corners, *rgba);
            }
            BgLayerOp::Image {
                image,
                built,
                origin_rect,
                primary_tile,
                repeat,
                ..
            } => {
                let cull_rect = visible_local_clip
                    .map(|vc| clip_rect.intersect(vc))
                    .unwrap_or(clip_rect);
                if cull_rect.width() <= 0.0 || cull_rect.height() <= 0.0 {
                    continue;
                }
                if !clip_corners.is_zero() {
                    target.push_clip_path(&build_rounded_rect_path(clip_rect, clip_corners));
                } else {
                    target.push_clip_rect(&clip_rect);
                }
                paint_tiled_image_layer(
                    target,
                    image,
                    built,
                    opacity,
                    *origin_rect,
                    *primary_tile,
                    *repeat,
                    cull_rect,
                    paint_scale,
                    tile_budget,
                );
                target.pop_clip();
            }
        }
    }
}

fn scale_alpha(c: AlphaColor<Srgb>, factor: f32) -> AlphaColor<Srgb> {
    if (factor - 1.0).abs() <= 1e-4 {
        return c;
    }
    AlphaColor::<Srgb>::new([
        c.components[0],
        c.components[1],
        c.components[2],
        (c.components[3] * factor).clamp(0.0, 1.0),
    ])
}

/// 绘制纯色矩形带；若轴向或二维 tile 总数超出预算，则退化为覆盖全可见区/未截断带的均值纯色，杜绝尾部留白。
fn fill_solid_bands(
    target: &mut vello_gpu::Scene,
    paint: AlphaColor<Srgb>,
    xs: &AxisTiles,
    ys: &AxisTiles,
    cull_rect: KurboRect,
    tile_budget: &mut usize,
) {
    if xs.spans.is_empty() || ys.spans.is_empty() {
        return;
    }
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let mut collapse_x = xs.seamless || xs.truncated;
    let mut collapse_y = ys.seamless || ys.truncated;
    if !collapse_x && !collapse_y {
        let total = xs.spans.len().saturating_mul(ys.spans.len());
        if total > 1 && total > limit {
            if ys.spans.len() <= limit
                && (xs.spans.len() > limit || xs.spans.len() >= ys.spans.len())
            {
                collapse_x = true;
            } else if xs.spans.len() <= limit {
                collapse_y = true;
            } else {
                collapse_x = true;
                collapse_y = true;
            }
        }
    }
    if collapse_x && !collapse_y && ys.spans.len() > 1 && ys.spans.len() > limit {
        collapse_y = true;
    }
    if collapse_y && !collapse_x && xs.spans.len() > 1 && xs.spans.len() > limit {
        collapse_x = true;
    }
    match (collapse_x, collapse_y) {
        (true, true) => {
            target.set_paint(scale_alpha(paint, xs.coverage * ys.coverage));
            target.fill_rect(&cull_rect);
            *tile_budget = tile_budget.saturating_sub(1);
        }
        (true, false) => {
            target.set_paint(scale_alpha(paint, xs.coverage));
            for &(ty, th) in &ys.spans {
                target.fill_rect(&KurboRect::new(cull_rect.x0, ty, cull_rect.x1, ty + th));
            }
            *tile_budget = tile_budget.saturating_sub(ys.spans.len());
        }
        (false, true) => {
            target.set_paint(scale_alpha(paint, ys.coverage));
            for &(tx, tw) in &xs.spans {
                target.fill_rect(&KurboRect::new(tx, cull_rect.y0, tx + tw, cull_rect.y1));
            }
            *tile_budget = tile_budget.saturating_sub(xs.spans.len());
        }
        (false, false) => {
            target.set_paint(paint);
            for &(tx, tw) in &xs.spans {
                for &(ty, th) in &ys.spans {
                    target.fill_rect(&KurboRect::new(tx, ty, tx + tw, ty + th));
                }
            }
            *tile_budget =
                tile_budget.saturating_sub(xs.spans.len().saturating_mul(ys.spans.len()));
        }
    }
}

/// 将 `tile_repeat_gradient` 的局部变换沿重复轴平移整周期倍至 `target_center` 附近，
/// 消除大负 `background-position` 或滚动偏移下 GPU `f32` 相位量化塌缩。
fn anchor_tile_repeat_xf(
    rep_xf: Affine,
    origin: f64,
    period: f64,
    target_center: f64,
    along_x: bool,
) -> Affine {
    if !period.is_finite() || period <= 0.0 {
        return rep_xf;
    }
    let k = ((target_center - origin) / period).floor();
    if k.is_finite() && k != 0.0 && k.abs() <= 9e15 {
        let shift = k * period;
        if shift.is_finite() {
            let tr = if along_x {
                Affine::translate((shift, 0.0))
            } else {
                Affine::translate((0.0, shift))
            };
            return tr * rep_xf;
        }
    }
    rep_xf
}

#[allow(clippy::too_many_arguments)]
fn paint_tiled_image_layer(
    target: &mut vello_gpu::Scene,
    image: &BackgroundImageLayer,
    built: &BuiltGradient,
    opacity: f32,
    origin_rect: KurboRect,
    primary_tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    cull_rect: KurboRect,
    paint_scale: PaintScale,
    tile_budget: &mut usize,
) {
    if cull_rect.width() <= 0.0 || cull_rect.height() <= 0.0 {
        return;
    }
    let tile_w = primary_tile.width();
    let tile_h = primary_tile.height();
    let phys_tile_w = tile_w * paint_scale.perp_scale_x();
    let phys_tile_h = tile_h * paint_scale.perp_scale_y();
    let seamless_x = matches!(
        repeat.x,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );
    let seamless_y = matches!(
        repeat.y,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );
    let full_x = AxisTiles::full(cull_rect.x0, cull_rect.width());
    let full_y = AxisTiles::full(cull_rect.y0, cull_rect.height());

    match built {
        BuiltGradient::Solid(paint) => {
            if seamless_x && seamless_y {
                *tile_budget = tile_budget.saturating_sub(1);
                target.set_paint(*paint);
                target.fill_rect(&cull_rect);
                return;
            }
            let xs = if seamless_x {
                full_x
            } else {
                tile_positions(
                    primary_tile.x0,
                    tile_w,
                    origin_rect.x0,
                    origin_rect.x1,
                    cull_rect.x0,
                    cull_rect.x1,
                    repeat.x,
                )
            };
            let ys = if seamless_y {
                full_y
            } else {
                tile_positions(
                    primary_tile.y0,
                    tile_h,
                    origin_rect.y0,
                    origin_rect.y1,
                    cull_rect.y0,
                    cull_rect.y1,
                    repeat.y,
                )
            };
            fill_solid_bands(target, *paint, &xs, &ys, cull_rect, tile_budget);
        }
        BuiltGradient::TinyConic => {
            if phys_tile_w < SUBPIXEL_REPEAT_THRESHOLD && phys_tile_h < SUBPIXEL_REPEAT_THRESHOLD {
                let avg = compute_tile_average(image, primary_tile, opacity);
                if seamless_x && seamless_y {
                    *tile_budget = tile_budget.saturating_sub(1);
                    target.set_paint(avg);
                    target.fill_rect(&cull_rect);
                    return;
                }
                if seamless_x {
                    let ys = tile_positions(
                        primary_tile.y0,
                        tile_h,
                        origin_rect.y0,
                        origin_rect.y1,
                        cull_rect.y0,
                        cull_rect.y1,
                        repeat.y,
                    );
                    fill_solid_bands(target, avg, &full_x, &ys, cull_rect, tile_budget);
                    return;
                }
                if seamless_y {
                    let xs = tile_positions(
                        primary_tile.x0,
                        tile_w,
                        origin_rect.x0,
                        origin_rect.x1,
                        cull_rect.x0,
                        cull_rect.x1,
                        repeat.x,
                    );
                    fill_solid_bands(target, avg, &xs, &full_y, cull_rect, tile_budget);
                    return;
                }
            }
            let xs = tile_positions(
                primary_tile.x0,
                tile_w,
                origin_rect.x0,
                origin_rect.x1,
                cull_rect.x0,
                cull_rect.x1,
                repeat.x,
            );
            let ys = tile_positions(
                primary_tile.y0,
                tile_h,
                origin_rect.y0,
                origin_rect.y1,
                cull_rect.y0,
                cull_rect.y1,
                repeat.y,
            );
            if xs.spans.is_empty() || ys.spans.is_empty() {
                return;
            }
            let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
            let total = xs.spans.len().saturating_mul(ys.spans.len());
            if xs.truncated || ys.truncated || (total > 1 && total > limit) {
                let avg = compute_tile_average(image, primary_tile, opacity);
                fill_solid_bands(target, avg, &xs, &ys, cull_rect, tile_budget);
                return;
            }
            emit_tiny_conic_tiles(
                target,
                image,
                opacity,
                paint_scale,
                cull_rect,
                &xs.spans,
                &ys.spans,
                tile_budget,
            );
        }
        BuiltGradient::Gradient {
            gradient,
            paint_transform,
            linear_fast,
            avg_color,
        } => {
            let resolve_avg =
                || avg_color.unwrap_or_else(|| compute_tile_average(image, primary_tile, opacity));
            let emit_or_fallback = |target: &mut vello_gpu::Scene,
                                    xs: &AxisTiles,
                                    ys: &AxisTiles,
                                    tile_budget: &mut usize| {
                if xs.spans.is_empty() || ys.spans.is_empty() {
                    return;
                }
                let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
                let total = xs.spans.len().saturating_mul(ys.spans.len());
                if xs.truncated || ys.truncated || (total > 1 && total > limit) {
                    fill_solid_bands(target, resolve_avg(), xs, ys, cull_rect, tile_budget);
                    return;
                }
                emit_gradient_tiles(
                    target,
                    cull_rect,
                    gradient,
                    *paint_transform,
                    primary_tile,
                    &xs.spans,
                    &ys.spans,
                    tile_budget,
                );
            };

            // 1D 轴对齐线性渐变（含单轴亚像素投影渐变）合批：
            // - 变化轴本身低于像素分辨极限且无缝重复时，先按预乘均色整带填充；
            // - 平行轴无缝重复且存在 `Extend::Repeat` 规范化渐变时，整条平行轴仅 1 次 `fill_rect`；
            // - 垂直不变轴无缝重复时直接拉满整条裁剪带，避免按 `xs × ys` 二维展开。
            if let Some(fast) = linear_fast {
                match fast.axis {
                    LinearAxis::Horizontal => {
                        if seamless_x && phys_tile_w < SUBPIXEL_REPEAT_THRESHOLD {
                            let avg = resolve_avg();
                            if seamless_y {
                                *tile_budget = tile_budget.saturating_sub(1);
                                target.set_paint(avg);
                                target.fill_rect(&cull_rect);
                            } else {
                                let ys = tile_positions(
                                    primary_tile.y0,
                                    tile_h,
                                    origin_rect.y0,
                                    origin_rect.y1,
                                    cull_rect.y0,
                                    cull_rect.y1,
                                    repeat.y,
                                );
                                fill_solid_bands(target, avg, &full_x, &ys, cull_rect, tile_budget);
                            }
                            return;
                        }
                        if seamless_x
                            && let Some((rep_grad, rep_xf)) = fast.tile_repeat_gradient.as_deref()
                        {
                            let rep_xf = if rep_grad.extend == Extend::Repeat {
                                anchor_tile_repeat_xf(
                                    *rep_xf,
                                    primary_tile.x0,
                                    tile_w,
                                    cull_rect.center().x,
                                    true,
                                )
                            } else {
                                *rep_xf
                            };
                            if seamless_y {
                                *tile_budget = tile_budget.saturating_sub(1);
                                if rep_xf != Affine::IDENTITY {
                                    target.set_paint_transform(rep_xf);
                                }
                                target.set_paint(rep_grad.clone());
                                target.fill_rect(&cull_rect);
                                if rep_xf != Affine::IDENTITY {
                                    target.reset_paint_transform();
                                }
                                return;
                            }
                            let ys = tile_positions(
                                primary_tile.y0,
                                tile_h,
                                origin_rect.y0,
                                origin_rect.y1,
                                cull_rect.y0,
                                cull_rect.y1,
                                repeat.y,
                            );
                            if ys.spans.is_empty() {
                                return;
                            }
                            let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
                            if ys.truncated || (ys.spans.len() > 1 && ys.spans.len() > limit) {
                                let dim = !ys.seamless && ys.coverage < 1.0 - 1e-4;
                                if dim {
                                    target.push_opacity_layer(ys.coverage);
                                }
                                if rep_xf != Affine::IDENTITY {
                                    target.set_paint_transform(rep_xf);
                                }
                                target.set_paint(rep_grad.clone());
                                target.fill_rect(&cull_rect);
                                if rep_xf != Affine::IDENTITY {
                                    target.reset_paint_transform();
                                }
                                if dim {
                                    target.pop_layer();
                                }
                                *tile_budget = tile_budget.saturating_sub(1);
                                return;
                            }
                            if rep_xf != Affine::IDENTITY {
                                target.set_paint_transform(rep_xf);
                            }
                            target.set_paint(rep_grad.clone());
                            for &(ty, th) in &ys.spans {
                                target.fill_rect(&KurboRect::new(
                                    cull_rect.x0,
                                    ty,
                                    cull_rect.x1,
                                    ty + th,
                                ));
                            }
                            if rep_xf != Affine::IDENTITY {
                                target.reset_paint_transform();
                            }
                            *tile_budget = tile_budget.saturating_sub(ys.spans.len());
                            return;
                        }
                        if seamless_y {
                            let xs = tile_positions(
                                primary_tile.x0,
                                tile_w,
                                origin_rect.x0,
                                origin_rect.x1,
                                cull_rect.x0,
                                cull_rect.x1,
                                repeat.x,
                            );
                            emit_or_fallback(target, &xs, &full_y, tile_budget);
                            return;
                        }
                    }
                    LinearAxis::Vertical => {
                        if seamless_y && phys_tile_h < SUBPIXEL_REPEAT_THRESHOLD {
                            let avg = resolve_avg();
                            if seamless_x {
                                *tile_budget = tile_budget.saturating_sub(1);
                                target.set_paint(avg);
                                target.fill_rect(&cull_rect);
                            } else {
                                let xs = tile_positions(
                                    primary_tile.x0,
                                    tile_w,
                                    origin_rect.x0,
                                    origin_rect.x1,
                                    cull_rect.x0,
                                    cull_rect.x1,
                                    repeat.x,
                                );
                                fill_solid_bands(target, avg, &xs, &full_y, cull_rect, tile_budget);
                            }
                            return;
                        }
                        if seamless_y
                            && let Some((rep_grad, rep_xf)) = fast.tile_repeat_gradient.as_deref()
                        {
                            let rep_xf = if rep_grad.extend == Extend::Repeat {
                                anchor_tile_repeat_xf(
                                    *rep_xf,
                                    primary_tile.y0,
                                    tile_h,
                                    cull_rect.center().y,
                                    false,
                                )
                            } else {
                                *rep_xf
                            };
                            if seamless_x {
                                *tile_budget = tile_budget.saturating_sub(1);
                                if rep_xf != Affine::IDENTITY {
                                    target.set_paint_transform(rep_xf);
                                }
                                target.set_paint(rep_grad.clone());
                                target.fill_rect(&cull_rect);
                                if rep_xf != Affine::IDENTITY {
                                    target.reset_paint_transform();
                                }
                                return;
                            }
                            let xs = tile_positions(
                                primary_tile.x0,
                                tile_w,
                                origin_rect.x0,
                                origin_rect.x1,
                                cull_rect.x0,
                                cull_rect.x1,
                                repeat.x,
                            );
                            if xs.spans.is_empty() {
                                return;
                            }
                            let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
                            if xs.truncated || (xs.spans.len() > 1 && xs.spans.len() > limit) {
                                let dim = !xs.seamless && xs.coverage < 1.0 - 1e-4;
                                if dim {
                                    target.push_opacity_layer(xs.coverage);
                                }
                                if rep_xf != Affine::IDENTITY {
                                    target.set_paint_transform(rep_xf);
                                }
                                target.set_paint(rep_grad.clone());
                                target.fill_rect(&cull_rect);
                                if rep_xf != Affine::IDENTITY {
                                    target.reset_paint_transform();
                                }
                                if dim {
                                    target.pop_layer();
                                }
                                *tile_budget = tile_budget.saturating_sub(1);
                                return;
                            }
                            if rep_xf != Affine::IDENTITY {
                                target.set_paint_transform(rep_xf);
                            }
                            target.set_paint(rep_grad.clone());
                            for &(tx, tw) in &xs.spans {
                                target.fill_rect(&KurboRect::new(
                                    tx,
                                    cull_rect.y0,
                                    tx + tw,
                                    cull_rect.y1,
                                ));
                            }
                            if rep_xf != Affine::IDENTITY {
                                target.reset_paint_transform();
                            }
                            *tile_budget = tile_budget.saturating_sub(xs.spans.len());
                            return;
                        }
                        if seamless_x {
                            let ys = tile_positions(
                                primary_tile.y0,
                                tile_h,
                                origin_rect.y0,
                                origin_rect.y1,
                                cull_rect.y0,
                                cull_rect.y1,
                                repeat.y,
                            );
                            emit_or_fallback(target, &full_x, &ys, tile_budget);
                            return;
                        }
                    }
                }
            }

            // 双轴均低于物理像素分辨极限的无缝平铺（单轴亚像素已在 `gradient_build` 投影为 1D `linear_fast`）：
            // 按有效周期的预乘均色填充对应区域，避免无界平铺与半盒截断。
            if phys_tile_w < SUBPIXEL_REPEAT_THRESHOLD && phys_tile_h < SUBPIXEL_REPEAT_THRESHOLD {
                if seamless_x && seamless_y {
                    *tile_budget = tile_budget.saturating_sub(1);
                    target.set_paint(resolve_avg());
                    target.fill_rect(&cull_rect);
                    return;
                }
                if seamless_x {
                    let ys = tile_positions(
                        primary_tile.y0,
                        tile_h,
                        origin_rect.y0,
                        origin_rect.y1,
                        cull_rect.y0,
                        cull_rect.y1,
                        repeat.y,
                    );
                    fill_solid_bands(target, resolve_avg(), &full_x, &ys, cull_rect, tile_budget);
                    return;
                }
                if seamless_y {
                    let xs = tile_positions(
                        primary_tile.x0,
                        tile_w,
                        origin_rect.x0,
                        origin_rect.x1,
                        cull_rect.x0,
                        cull_rect.x1,
                        repeat.x,
                    );
                    fill_solid_bands(target, resolve_avg(), &xs, &full_y, cull_rect, tile_budget);
                    return;
                }
            }

            let xs = tile_positions(
                primary_tile.x0,
                tile_w,
                origin_rect.x0,
                origin_rect.x1,
                cull_rect.x0,
                cull_rect.x1,
                repeat.x,
            );
            let ys = tile_positions(
                primary_tile.y0,
                tile_h,
                origin_rect.y0,
                origin_rect.y1,
                cull_rect.y0,
                cull_rect.y1,
                repeat.y,
            );
            emit_or_fallback(target, &xs, &ys, tile_budget);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_gradient_tiles(
    target: &mut vello_gpu::Scene,
    cull_rect: KurboRect,
    gradient: &Gradient,
    paint_transform: Affine,
    primary_tile: KurboRect,
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    tile_budget: &mut usize,
) {
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let mut emitted = 0usize;
    'tiles: for &(tx, tw) in xs {
        for &(ty, th) in ys {
            if emitted >= limit {
                break 'tiles;
            }
            emitted += 1;
            let tile = KurboRect::new(tx, ty, tx + tw, ty + th);
            let dx = tx - primary_tile.x0;
            let dy = ty - primary_tile.y0;
            let mut tile_xf = if dx == 0.0 && dy == 0.0 {
                paint_transform
            } else {
                Affine::translate((dx, dy)) * paint_transform
            };
            // 对所有 `Extend::Repeat` 线性渐变（重复线性、对角 1D 投影、远心线性化圆锥/径向）按周期取模并沿等值线
            // 正交重锚定到当前瓦片可见中心，防止超大平铺位移（如 `-20_000_000px`）在 GPU `f32` 中丢失相位。
            if gradient.extend == Extend::Repeat
                && let GradientKind::Linear(pos) = gradient.kind
            {
                let [a, b, c, d, _, _] = paint_transform.as_coeffs();
                let v = pos.end - pos.start;
                let px = a * v.x + c * v.y;
                let py = b * v.x + d * v.y;
                let p_sq = px * px + py * py;
                if p_sq.is_finite() && p_sq > 0.0 {
                    let vis = tile.intersect(cull_rect);
                    let anchor = if vis.width() > 0.0 && vis.height() > 0.0 {
                        vis.center()
                    } else {
                        tile.center()
                    };
                    let base_o = paint_transform * pos.start;
                    let rel_x = (anchor.x - base_o.x) - dx;
                    let rel_y = (anchor.y - base_o.y) - dy;
                    if dx != 0.0 || dy != 0.0 || rel_x.abs().max(rel_y.abs()) > 1024.0 * p_sq.sqrt()
                    {
                        let alpha = (rel_x * px + rel_y * py) / p_sq;
                        let beta = (rel_x * (-py) + rel_y * px) / p_sq;
                        let k = alpha.floor();
                        if k.is_finite() && beta.is_finite() && k.abs() <= 9e15 {
                            let sx = k * px - beta * py;
                            let sy = k * py + beta * px;
                            if sx.is_finite() && sy.is_finite() {
                                tile_xf = Affine::translate((dx + sx, dy + sy)) * paint_transform;
                            }
                        }
                    }
                }
            }
            if tile_xf != Affine::IDENTITY {
                target.set_paint_transform(tile_xf);
            }
            target.set_paint(gradient.clone());
            target.fill_rect(&tile);
            if tile_xf != Affine::IDENTITY {
                target.reset_paint_transform();
            }
        }
    }
    *tile_budget = tile_budget.saturating_sub(emitted);
}

#[allow(clippy::too_many_arguments)]
fn emit_tiny_conic_tiles(
    target: &mut vello_gpu::Scene,
    image: &BackgroundImageLayer,
    opacity: f32,
    paint_scale: PaintScale,
    cull_rect: KurboRect,
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    tile_budget: &mut usize,
) {
    let BackgroundImageLayer::ConicGradient {
        from_angle,
        center,
        interpolation,
        stops: raw_stops,
        ..
    } = image
    else {
        return;
    };
    let cs = map_color_space(interpolation.color_space);
    let hue = map_hue_direction(interpolation.hue_direction);
    let Some(entries) = resolve_author_entries(raw_stops, 1.0, true, opacity) else {
        return;
    };
    if entries.len() < 2 {
        return;
    }
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    if !span.is_finite() || span <= 0.0 {
        return;
    }
    let from_deg = from_angle.to_f64_deg().rem_euclid(360.0);
    let (norm_stops, g_cs, g_hue) =
        materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let mut vis_tiles: Vec<(KurboRect, KurboRect)> = Vec::new();
    'collect: for &(tx, tw) in xs {
        for &(ty, th) in ys {
            let tile = KurboRect::new(tx, ty, tx + tw, ty + th);
            let vis = tile.intersect(cull_rect);
            if vis.width() > 0.0 && vis.height() > 0.0 {
                vis_tiles.push((tile, vis));
                if vis_tiles.len() >= limit {
                    break 'collect;
                }
            }
        }
    }
    let total = vis_tiles.len();
    let mut emitted = 0usize;
    for (idx, &(tile, vis)) in vis_tiles.iter().enumerate() {
        let layer_rem = limit.saturating_sub(emitted);
        if layer_rem == 0 {
            break;
        }
        let tile_cap = layer_rem.saturating_sub(total - idx - 1).max(1);
        let cx = tile.x0 + resolve_lp_f64(center.x, tile.width());
        let cy = tile.y0 + resolve_lp_f64(center.y, tile.height());
        emitted += emit_tiny_conic_subdivs(
            target,
            vis,
            cx,
            cy,
            from_deg,
            &entries,
            first_t,
            span,
            cs,
            hue,
            &norm_stops,
            g_cs,
            g_hue,
            paint_scale,
            tile_cap,
        );
    }
    *tile_budget = tile_budget.saturating_sub(emitted);
}

#[allow(clippy::too_many_arguments)]
fn emit_tiny_conic_subdivs(
    target: &mut vello_gpu::Scene,
    vis: KurboRect,
    cx: f64,
    cy: f64,
    from_deg: f64,
    entries: &[ResolvedEntry],
    first_t: f64,
    span: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    norm_stops: &ColorStops,
    g_cs: ColorSpaceTag,
    g_hue: HueDirection,
    paint_scale: PaintScale,
    tile_cap: usize,
) -> usize {
    let sx = paint_scale.axis_x();
    let sy = paint_scale.axis_y();
    let snap_mid = |a: f64, b: f64, axis_scale: f64| {
        let raw = 0.5 * (a + b);
        if axis_scale.is_finite()
            && axis_scale > 0.0
            && (b - a) * axis_scale >= 2.0
            && (raw * axis_scale).abs() < 4.5e15
        {
            let s = (raw * axis_scale).round() / axis_scale;
            if s > a + 0.25 * (b - a) && s < b - 0.25 * (b - a) {
                return s;
            }
        }
        raw
    };
    let mut queue: VecDeque<(KurboRect, u8)> = VecDeque::new();
    queue.push_back((vis, 0));
    let mut emitted = 0usize;
    while let Some((sub, depth)) = queue.pop_front() {
        let arc_phys = paint_scale.conic_max_radius_phys(sub, cx, cy) * 2.0 * PI * span;
        if !arc_phys.is_finite() || arc_phys < SUBPIXEL_REPEAT_THRESHOLD {
            target.set_paint(average_conic_tile_2d(
                entries, true, sub, cx, cy, from_deg, cs, hue,
            ));
            target.fill_rect(&sub);
            emitted += 1;
            continue;
        }
        let phase_err = tiny_conic_phase_err(sub, cx, cy, span);
        let emit_linear = |target: &mut vello_gpu::Scene| {
            let sc = sub.center();
            let (grad, xf) = linearize_tiny_conic_stops(
                norm_stops.clone(),
                g_cs,
                g_hue,
                first_t,
                span,
                cx,
                cy,
                from_deg,
                sc,
                sc,
            );
            if xf != Affine::IDENTITY {
                target.set_paint_transform(xf);
            }
            target.set_paint(grad);
            target.fill_rect(&sub);
            if xf != Affine::IDENTITY {
                target.reset_paint_transform();
            }
        };
        if phase_err.is_some_and(|e| e <= TINY_CONIC_MAX_PHASE_ERR) {
            emit_linear(target);
            emitted += 1;
            continue;
        }
        let pw = sub.width() * sx;
        let ph = sub.height() * sy;
        let can_depth = depth < MAX_TINY_CONIC_DEPTH && pw.max(ph) >= 1.5;
        let can_2 = can_depth && emitted + queue.len() + 2 <= tile_cap;
        let can_4 = can_depth && emitted + queue.len() + 4 <= tile_cap;
        if can_4 && pw <= 2.0 * ph && ph <= 2.0 * pw {
            let mx = snap_mid(sub.x0, sub.x1, sx);
            let my = snap_mid(sub.y0, sub.y1, sy);
            queue.push_back((KurboRect::new(sub.x0, sub.y0, mx, my), depth + 1));
            queue.push_back((KurboRect::new(mx, sub.y0, sub.x1, my), depth + 1));
            queue.push_back((KurboRect::new(sub.x0, my, mx, sub.y1), depth + 1));
            queue.push_back((KurboRect::new(mx, my, sub.x1, sub.y1), depth + 1));
            continue;
        }
        if can_2 {
            if pw >= ph {
                let mx = snap_mid(sub.x0, sub.x1, sx);
                queue.push_back((KurboRect::new(sub.x0, sub.y0, mx, sub.y1), depth + 1));
                queue.push_back((KurboRect::new(mx, sub.y0, sub.x1, sub.y1), depth + 1));
            } else {
                let my = snap_mid(sub.y0, sub.y1, sy);
                queue.push_back((KurboRect::new(sub.x0, sub.y0, sub.x1, my), depth + 1));
                queue.push_back((KurboRect::new(sub.x0, my, sub.x1, sub.y1), depth + 1));
            }
            continue;
        }
        if phase_err.is_some_and(|e| e <= 0.15 || pw.max(ph) <= 1.5) {
            emit_linear(target);
        } else {
            target.set_paint(average_conic_tile_2d(
                entries, true, sub, cx, cy, from_deg, cs, hue,
            ));
            target.fill_rect(&sub);
        }
        emitted += 1;
    }
    emitted
}

fn fill_box(target: &mut vello_gpu::Scene, rect: KurboRect, corners: CornerRadii, rgba: [u8; 4]) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    target.set_paint(color(rgba));
    if corners.is_zero() {
        target.fill_rect(&rect);
    } else {
        target.fill_path(&build_rounded_rect_path(rect, corners));
    }
}

fn resolve_bg_box(
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    box_kind: BackgroundBoxVal,
) -> (KurboRect, CornerRadii) {
    match box_kind {
        BackgroundBoxVal::BorderBox
        | BackgroundBoxVal::Text
        | BackgroundBoxVal::BorderArea
        | BackgroundBoxVal::BorderAreaText => (border_rect, corners),
        BackgroundBoxVal::PaddingBox => {
            let r = inset_rect(
                border_rect,
                f64::from(border_widths[0]),
                f64::from(border_widths[1]),
                f64::from(border_widths[2]),
                f64::from(border_widths[3]),
            );
            let c = corners
                .inset(
                    f64::from(border_widths[0]),
                    f64::from(border_widths[1]),
                    f64::from(border_widths[2]),
                    f64::from(border_widths[3]),
                )
                .clamp_overlap(r.width(), r.height());
            (r, c)
        }
        BackgroundBoxVal::ContentBox => {
            let top = f64::from(border_widths[0]) + f64::from(padding_widths[0]);
            let right = f64::from(border_widths[1]) + f64::from(padding_widths[1]);
            let bottom = f64::from(border_widths[2]) + f64::from(padding_widths[2]);
            let left = f64::from(border_widths[3]) + f64::from(padding_widths[3]);
            let r = inset_rect(border_rect, top, right, bottom, left);
            let c = corners
                .inset(top, right, bottom, left)
                .clamp_overlap(r.width(), r.height());
            (r, c)
        }
    }
}

fn resolve_tile_size(origin: KurboRect, size: BackgroundSizeLayer) -> (f64, f64) {
    let w = origin.width();
    let h = origin.height();
    match size {
        // CSS 渐变无固有宽高比，`cover`/`contain`/`auto` 均占满定位盒。
        BackgroundSizeLayer::Cover | BackgroundSizeLayer::Contain => (w, h),
        BackgroundSizeLayer::Explicit(sx, sy) => {
            let rw = match sx {
                LengthPercentageOrAuto::Auto => w,
                LengthPercentageOrAuto::Value(lp) => resolve_lp_f64(lp, w).max(0.0),
            };
            let rh = match sy {
                LengthPercentageOrAuto::Auto => h,
                LengthPercentageOrAuto::Value(lp) => resolve_lp_f64(lp, h).max(0.0),
            };
            (rw, rh)
        }
    }
}

/// 在 `f64` 下解析 `LengthPercentage`，避免 `2^25 px` 量级色标/圆心/背景定位经 `f32` 量化丢失 `1/60 px` 精度。
pub(super) fn resolve_lp_f64(lp: LengthPercentage, basis: f64) -> f64 {
    match lp {
        LengthPercentage::Px(px) => px.to_f64_px(),
        LengthPercentage::Percent(pct) => basis * (pct.to_f64_percent() / 100.0),
        LengthPercentage::Calc { percent, px } => {
            basis * (percent.to_f64_percent() / 100.0) + px.to_f64_px()
        }
        LengthPercentage::Math(id) => f64::from(id.resolve_px(basis as f32)),
    }
}

/// 按 CSS Backgrounds 3 计算单轴平铺区间 `(pos, size)`：
/// - `Round` 的尺寸已在调用方相对 `origin` 缩放完毕，这里与 `Repeat` 共享同一套锚定于 `tile_origin` 的周期网格；
/// - `Space` 相对定位区 `[origin_min, origin_max]` 计算间距，并在绘制区超出定位区时按相同周期延展。
#[allow(clippy::too_many_arguments)]
fn tile_positions(
    tile_origin: f64,
    tile_size: f64,
    origin_min: f64,
    origin_max: f64,
    cull_min: f64,
    cull_max: f64,
    axis: BackgroundRepeatAxis,
) -> AxisTiles {
    let empty = AxisTiles {
        spans: Vec::new(),
        truncated: false,
        seamless: false,
        coverage: 1.0,
    };
    if !tile_size.is_finite()
        || tile_size <= 0.0
        || cull_max <= cull_min
        || !((cull_max - cull_min) / tile_size).is_finite()
    {
        return empty;
    }
    match axis {
        BackgroundRepeatAxis::NoRepeat => {
            if tile_origin + tile_size <= cull_min || tile_origin >= cull_max {
                empty
            } else {
                AxisTiles {
                    spans: vec![(tile_origin, tile_size)],
                    truncated: false,
                    seamless: false,
                    coverage: 1.0,
                }
            }
        }
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round => {
            let first_f = ((cull_min - tile_origin) / tile_size).floor();
            let last_f = ((cull_max - tile_origin) / tile_size).ceil() - 1.0;
            if !first_f.is_finite() || !last_f.is_finite() {
                return AxisTiles {
                    spans: vec![(cull_min, cull_max - cull_min)],
                    truncated: true,
                    seamless: true,
                    coverage: 1.0,
                };
            }
            if last_f < first_f {
                return empty;
            }
            let count_f = last_f - first_f + 1.0;
            if !count_f.is_finite()
                || count_f > MAX_REPEAT_TILES_PER_AXIS as f64
                || first_f.abs() >= 1e15
                || last_f.abs() >= 1e15
            {
                return AxisTiles {
                    spans: vec![(cull_min, cull_max - cull_min)],
                    truncated: true,
                    seamless: true,
                    coverage: 1.0,
                };
            }
            let count = count_f as usize;
            let spans = (0..count)
                .map(|i| (tile_origin + (first_f + i as f64) * tile_size, tile_size))
                .collect();
            AxisTiles {
                spans,
                truncated: false,
                seamless: true,
                coverage: 1.0,
            }
        }
        BackgroundRepeatAxis::Space => {
            let origin_span = (origin_max - origin_min).max(0.0);
            let n_f = (origin_span / tile_size).floor();
            if !n_f.is_finite() {
                return AxisTiles {
                    spans: vec![(cull_min, cull_max - cull_min)],
                    truncated: true,
                    seamless: true,
                    coverage: 1.0,
                };
            }
            if n_f <= 1.0 {
                if tile_origin + tile_size <= cull_min || tile_origin >= cull_max {
                    empty
                } else {
                    AxisTiles {
                        spans: vec![(tile_origin, tile_size)],
                        truncated: false,
                        seamless: false,
                        coverage: 1.0,
                    }
                }
            } else {
                let gap = ((origin_span - n_f * tile_size) / (n_f - 1.0)).max(0.0);
                let step = tile_size + gap;
                let seamless = gap <= tile_size * 1e-9;
                let coverage = (tile_size / step).clamp(0.0, 1.0) as f32;
                let k_first_f = ((cull_min - origin_min - tile_size) / step).floor() + 1.0;
                let k_last_f = ((cull_max - origin_min) / step).ceil() - 1.0;
                if !k_first_f.is_finite() || !k_last_f.is_finite() {
                    return AxisTiles {
                        spans: vec![(cull_min, cull_max - cull_min)],
                        truncated: true,
                        seamless,
                        coverage,
                    };
                }
                if k_last_f < k_first_f {
                    return empty;
                }
                let count_f = k_last_f - k_first_f + 1.0;
                if !count_f.is_finite()
                    || count_f > MAX_REPEAT_TILES_PER_AXIS as f64
                    || k_first_f.abs() >= 1e15
                    || k_last_f.abs() >= 1e15
                {
                    return AxisTiles {
                        spans: vec![(cull_min, cull_max - cull_min)],
                        truncated: true,
                        seamless,
                        coverage,
                    };
                }
                let count = count_f as usize;
                let spans = (0..count)
                    .map(|i| (origin_min + (k_first_f + i as f64) * step, tile_size))
                    .filter(|&(pos, sz)| pos + sz > cull_min && pos < cull_max)
                    .collect();
                AxisTiles {
                    spans,
                    truncated: false,
                    seamless,
                    coverage,
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "tests/gradient_tests.rs"]
mod tests;

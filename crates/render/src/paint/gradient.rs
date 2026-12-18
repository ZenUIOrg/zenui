//! CSS 背景渐变与多图层背景绘制原语（`linear-gradient`、`radial-gradient`、`conic-gradient`、
//! `repeating-*`、`background-size`、`background-position`、`background-repeat`、`background-origin`、
//! `background-clip` 含 `background-clip: text`）。
//!
//! 全部背景底色与图像图层按 CSS Backgrounds 3 声明逆序在单阶段内统一编码：
//! - 盒裁剪图层直接按各自 `border-box`/`padding-box`/`content-box` 裁剪绘制；
//! - 连续的 `background-clip: text` 图层合批进单次 `vello_gpu` 隔离 `Compose::SrcIn` 字形蒙版层，
//!   既严格维持混合裁剪时的 CSS 图层堆叠顺序，又避免按 tile 重复提交字形。

use vello_gpu::color::{AlphaColor, Srgb};
use vello_gpu::kurbo::{Affine, Rect as KurboRect};
use vello_gpu::peniko::{BlendMode, Compose, Gradient, Mix};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, FixedPercent, LengthPercentage, LengthPercentageOrAuto,
};

use crate::scene::{PaintVisuals, ResolvedStyle};

use super::PaintScale;
use super::gradient_build::{
    BuiltGradient, LinearAxis, SUBPIXEL_REPEAT_THRESHOLD, build_gradient_paint,
    compute_tile_average,
};
use super::shape::{CornerRadii, build_rounded_rect_path, inset_rect};
use super::{color, push_self_overflow_clip, with_opacity};

/// 单帧所有背景图层共享的最大 tile 绘制预算，防止多层小尺寸 2D 渐变放大为帧级 CPU/GPU DoS。
pub(super) const MAX_FRAME_BG_TILES: usize = 65_536;
const MAX_LAYER_BG_TILES: usize = 16_384;
const MAX_REPEAT_TILES_PER_AXIS: i64 = 4096;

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
            let tile_x = origin_rect.x0 + resolve_bg_pos(pos_x, origin_rect.width() - tile_w);
            let tile_y = origin_rect.y0 + resolve_bg_pos(pos_y, origin_rect.height() - tile_h);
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
                            let rep_xf = *rep_xf;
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
                            let rep_xf = *rep_xf;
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
            let tile_xf = if dx == 0.0 && dy == 0.0 {
                paint_transform
            } else {
                Affine::translate((dx, dy)) * paint_transform
            };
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
                LengthPercentageOrAuto::Value(lp) => f64::from(lp.resolve_px(w as f32)).max(0.0),
            };
            let rh = match sy {
                LengthPercentageOrAuto::Auto => h,
                LengthPercentageOrAuto::Value(lp) => f64::from(lp.resolve_px(h as f32)).max(0.0),
            };
            (rw, rh)
        }
    }
}

fn resolve_bg_pos(pos: LengthPercentage, free_space: f64) -> f64 {
    f64::from(pos.resolve_px(free_space as f32))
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
            let first = ((cull_min - tile_origin) / tile_size).floor() as i64;
            let last = ((cull_max - tile_origin) / tile_size).ceil() as i64 - 1;
            if last < first {
                return empty;
            }
            let raw_count = last.saturating_sub(first).saturating_add(1);
            if raw_count > MAX_REPEAT_TILES_PER_AXIS {
                return AxisTiles {
                    spans: vec![(cull_min, cull_max - cull_min)],
                    truncated: true,
                    seamless: true,
                    coverage: 1.0,
                };
            }
            let spans = (0..raw_count)
                .map(|i| {
                    let idx = first.saturating_add(i);
                    (tile_origin + (idx as f64) * tile_size, tile_size)
                })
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
            let n = (origin_span / tile_size).floor() as i64;
            if n <= 1 {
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
                let gap = (origin_span - (n as f64) * tile_size) / ((n - 1) as f64);
                let step = tile_size + gap;
                let seamless = gap <= tile_size * 1e-9;
                let k_first = ((cull_min - origin_min - tile_size) / step).floor() as i64 + 1;
                let k_last = ((cull_max - origin_min) / step).ceil() as i64 - 1;
                if k_last < k_first {
                    return empty;
                }
                let raw_count = k_last.saturating_sub(k_first).saturating_add(1);
                let coverage = (tile_size / step).clamp(0.0, 1.0) as f32;
                if raw_count > MAX_REPEAT_TILES_PER_AXIS {
                    return AxisTiles {
                        spans: vec![(cull_min, cull_max - cull_min)],
                        truncated: true,
                        seamless,
                        coverage,
                    };
                }
                let spans = (0..raw_count)
                    .map(|i| {
                        let k = k_first.saturating_add(i);
                        (origin_min + (k as f64) * step, tile_size)
                    })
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
mod tests {
    use super::*;

    #[test]
    fn axis_tiles_seamless_preserves_space_gaps_and_collapses_truncated_x_with_seamless_y() {
        // `Space` with tile=1000, origin=2001 has a real 1px gap (coverage = 0.999001) and must NOT be marked seamless.
        let spaced = tile_positions(
            0.0,
            1000.0,
            0.0,
            2001.0,
            0.0,
            2001.0,
            BackgroundRepeatAxis::Space,
        );
        assert!(
            !spaced.seamless,
            "Space axis with 1px gap must not be seamless"
        );
        assert!(!spaced.truncated);
        assert_eq!(spaced.spans.len(), 2);
        assert!((spaced.spans[1].0 - 1001.0).abs() < 1e-6);

        let mut scene = vello_gpu::Scene::new(100, 100);
        let mut budget = 1000usize;
        let full_y = AxisTiles::full(0.0, 100.0);
        fill_solid_bands(
            &mut scene,
            AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0]),
            &spaced,
            &full_y,
            KurboRect::new(0.0, 0.0, 2001.0, 100.0),
            &mut budget,
        );
        // Must emit 2 distinct vertical strips (preserving the 1px gap), NOT collapse to 1 rect!
        assert_eq!(budget, 998);

        // Truncated X + seamless Y (200 spans) must collapse to a single rect (budget -= 1, not 200).
        let trunc_x = AxisTiles {
            spans: vec![(0.0, 100.0)],
            truncated: true,
            seamless: true,
            coverage: 1.0,
        };
        let seamless_y = AxisTiles {
            spans: (0..200).map(|i| (i as f64, 1.0)).collect(),
            truncated: false,
            seamless: true,
            coverage: 1.0,
        };
        let mut budget2 = 1000usize;
        fill_solid_bands(
            &mut scene,
            AlphaColor::<Srgb>::new([0.0, 0.0, 1.0, 1.0]),
            &trunc_x,
            &seamless_y,
            KurboRect::new(0.0, 0.0, 100.0, 200.0),
            &mut budget2,
        );
        assert_eq!(
            budget2, 999,
            "truncated X + seamless Y must collapse to 1 rect"
        );

        // Scale-invariant `tile_positions`: tiny logical tile `2^-20` under huge composed scale
        // must still emit valid tiles instead of being discarded by `<= 1e-9` or `<= 1e-6`!
        let tiny_sz = 2.0_f64.powi(-20);
        let tiny_tiles = tile_positions(
            0.0,
            tiny_sz,
            0.0,
            5.0 * tiny_sz,
            0.0,
            5.0 * tiny_sz,
            BackgroundRepeatAxis::Repeat,
        );
        assert_eq!(tiny_tiles.spans.len(), 5);
        assert!(!tiny_tiles.truncated && tiny_tiles.seamless);
    }
}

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
use vello_gpu::peniko::{BlendMode, Compose, Extend, Mix};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BlendModeVal, FixedPercent, LengthPercentage,
};

use crate::scene::{PaintVisuals, ResolvedStyle};

use super::PaintScale;
use super::blend::{blend_mode_to_vello, resolve_bg_box, resolve_tile_size};
use super::gradient_avg::{average_conic_tile_2d, average_linear_tile_2d, average_radial_tile_2d};
use super::gradient_bands::{
    compute_tile_grid_strides, emit_1d_repeat_strips, emit_gradient_tiles, emit_stops_1d_tiles,
    plan_solid_band_grid, tile_positions,
};
use super::gradient_build::{
    BuiltGradient, LinearAxis, SUBPIXEL_REPEAT_THRESHOLD, build_gradient_paint, last_stop_rgba,
    resolve_linear_dir,
};
use super::gradient_overlay::emit_overlay_tiles;
use super::gradient_radial::resolve_radial_geom;
use super::gradient_stops::{map_color_space, map_hue_direction, resolve_author_entries};
use super::gradient_subdiv::{AdaptivePlan, emit_adaptive_tiles};
use super::shape::{CornerRadii, build_rounded_rect_path};
use super::{color, push_self_overflow_clip, with_opacity};

/// 单帧所有背景图层共享的最大 tile 绘制预算，防止多层小尺寸 2D 渐变放大为帧级 CPU/GPU DoS。
pub(crate) const MAX_FRAME_BG_TILES: usize = 65_536;
pub(super) const MAX_LAYER_BG_TILES: usize = 16_384;
pub(super) const MAX_REPEAT_TILES_PER_AXIS: i64 = 4096;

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
        blend_mode: BlendModeVal,
    },
}

impl BgLayerOp<'_> {
    const fn clip(&self) -> BackgroundBoxVal {
        match self {
            Self::Color { clip, .. } | Self::Image { clip, .. } => *clip,
        }
    }
}

pub(super) struct AxisTiles {
    pub(super) spans: Vec<(f64, f64)>,
    pub(super) truncated: bool,
    /// 该轴是否严格无缝（`Repeat`/`Round` 或 `gap <= 1e-9` 的 `Space`），避免极小真间隙被 `coverage` 近似吞掉。
    pub(super) seamless: bool,
    /// `Space` 轴发生预算溢出时用于整带均值回退的覆盖率 `tile_size / step`（其余模式为 `1.0`）。
    pub(super) coverage: f32,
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
    item_transform: Affine,
    has_text: bool,
    text_mask_bounds: KurboRect,
    tile_budget: &mut usize,
    mut draw_glyph_mask: impl FnMut(&mut vello_gpu::Scene),
) {
    if !paint_scale.is_invertible() || !item_transform.inverse().is_finite() {
        return;
    }
    let opacity = 1.0_f32;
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

    // 纯色单背景快路径（跳过 `ops` 堆分配，覆盖绝大多数 UI 元素）。
    if images.is_none() && bottom_clip != BackgroundBoxVal::Text {
        if let Some(rgba) = bg_color {
            let tinted = with_opacity(rgba, opacity);
            if tinted[3] > 0 {
                let (clip_rect, clip_corners) = resolve_bg_box(
                    border_rect,
                    border_widths,
                    padding_widths,
                    corners,
                    bottom_clip,
                );
                if clip_rect.width() > 0.0 && clip_rect.height() > 0.0 {
                    fill_box(target, clip_rect, clip_corners, tinted);
                }
            }
        }
        return;
    }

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
        let blend_slice = layers
            .and_then(|l| l.blend_modes.as_deref())
            .filter(|s| !s.is_empty());
        let fallback_blend = visuals.map_or(BlendModeVal::Normal, |v| v.bg_blend_mode);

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
            let blend_mode = blend_slice
                .map(|s| s[idx % s.len()])
                .unwrap_or(fallback_blend);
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

            let layer_clip_rect = if clip_box_kind == BackgroundBoxVal::Text {
                if !has_text {
                    continue;
                }
                text_mask_bounds
            } else {
                resolve_bg_box(
                    border_rect,
                    border_widths,
                    padding_widths,
                    corners,
                    clip_box_kind,
                )
                .0
            };
            if layer_clip_rect.width() <= 0.0 || layer_clip_rect.height() <= 0.0 {
                continue;
            }
            let layer_cull = visible_local_clip
                .map(|vc| layer_clip_rect.intersect(vc))
                .unwrap_or(layer_clip_rect);
            if layer_cull.width() <= 0.0 || layer_cull.height() <= 0.0 {
                continue;
            }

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
            let tile_x = origin_rect.x0 + pos_x.resolve_px_f64(origin_rect.width() - tile_w);
            let tile_y = origin_rect.y0 + pos_y.resolve_px_f64(origin_rect.height() - tile_h);
            let primary_tile = KurboRect::new(tile_x, tile_y, tile_x + tile_w, tile_y + tile_h);

            let Some(built) = build_gradient_paint(
                image,
                primary_tile,
                repeat,
                opacity,
                paint_scale,
                Some(layer_cull),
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
                blend_mode,
            });
        }
    }

    // 按 CSS Compositing 1 规范，`background-blend-mode` 在元素自身隔离的背景组内混合，绝不穿透到元素后方内容。
    let any_bg_blend = ops.iter().any(|op| {
        matches!(
            op,
            BgLayerOp::Image { blend_mode, .. } if blend_mode_to_vello(*blend_mode).is_some()
        )
    });
    if any_bg_blend {
        target.push_layer(None, None, None, None, None);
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
            let self_clipped = push_self_overflow_clip(
                target,
                border_rect,
                border_widths,
                corners,
                style,
                visuals,
            );
            let has_prior_box_layer = start > 0 && any_bg_blend;
            if has_prior_box_layer {
                // 若下方存在非 `text` 盒裁剪背景层且含非 `Normal` 混合，逐层以字形蒙版裁剪后再与下方背景混合。
                for op in &ops[start..i] {
                    match op {
                        BgLayerOp::Color { rgba, .. } => {
                            target.push_layer(None, None, None, None, None);
                            draw_glyph_mask(target);
                            target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::SrcIn));
                            target.set_paint(color(*rgba));
                            target.fill_rect(&text_cull);
                            target.pop_layer();
                            target.pop_layer();
                        }
                        BgLayerOp::Image {
                            image,
                            built,
                            origin_rect,
                            primary_tile,
                            repeat,
                            blend_mode,
                            ..
                        } => {
                            let blend = blend_mode_to_vello(*blend_mode);
                            target.push_layer(None, blend, None, None, None);
                            draw_glyph_mask(target);
                            target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::SrcIn));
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
                                item_transform,
                                tile_budget,
                            );
                            target.pop_layer();
                            target.pop_layer();
                        }
                    }
                }
            } else {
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
                            blend_mode,
                            ..
                        } => {
                            let blend = blend_mode_to_vello(*blend_mode);
                            if let Some(bm) = blend {
                                target.push_blend_layer(bm);
                            }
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
                                item_transform,
                                tile_budget,
                            );
                            if blend.is_some() {
                                target.pop_layer();
                            }
                        }
                    }
                }
                target.pop_layer();
                target.pop_layer();
            }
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
                blend_mode,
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
                let blend = blend_mode_to_vello(*blend_mode);
                if let Some(bm) = blend {
                    target.push_blend_layer(bm);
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
                    item_transform,
                    tile_budget,
                );
                if blend.is_some() {
                    target.pop_layer();
                }
                target.pop_clip();
            }
        }
    }
    if any_bg_blend {
        target.pop_layer();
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

/// 绘制纯色矩形带；统一经 `plan_solid_band_grid` 折叠无缝/截断/超预算/亚像素 `space` 轴，
/// 并对未折叠且相邻瓦片共享设备像素的网格按 `(s_x, s_y)` 以 `Compose::Plus` 无损合批。
#[allow(clippy::too_many_arguments)]
fn fill_solid_bands(
    target: &mut vello_gpu::Scene,
    paint: AlphaColor<Srgb>,
    xs: &AxisTiles,
    ys: &AxisTiles,
    cull_rect: KurboRect,
    paint_scale: PaintScale,
    item_transform: Affine,
    tile_budget: &mut usize,
) {
    if xs.spans.is_empty() || ys.spans.is_empty() {
        return;
    }
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let (collapse_x, collapse_y, s_x, s_y) = plan_solid_band_grid(
        &xs.spans,
        xs.seamless,
        xs.truncated,
        &ys.spans,
        ys.seamless,
        ys.truncated,
        limit,
        paint_scale,
        item_transform,
    );
    let full_x_arr = [(cull_rect.x0, cull_rect.width())];
    let full_y_arr = [(cull_rect.y0, cull_rect.height())];
    let (eff_xs, eff_ys, eff_paint) = match (collapse_x, collapse_y) {
        (true, true) => (
            full_x_arr.as_slice(),
            full_y_arr.as_slice(),
            scale_alpha(paint, xs.coverage * ys.coverage),
        ),
        (true, false) => (
            full_x_arr.as_slice(),
            ys.spans.as_slice(),
            scale_alpha(paint, xs.coverage),
        ),
        (false, true) => (
            xs.spans.as_slice(),
            full_y_arr.as_slice(),
            scale_alpha(paint, ys.coverage),
        ),
        (false, false) => (xs.spans.as_slice(), ys.spans.as_slice(), paint),
    };
    if s_x <= 1 && s_y <= 1 {
        target.set_paint(eff_paint);
        for &(tx, tw) in eff_xs {
            for &(ty, th) in eff_ys {
                target.fill_rect(&KurboRect::new(tx, ty, tx + tw, ty + th));
            }
        }
    } else {
        target.push_layer(None, None, None, None, None);
        let mut first = true;
        for bx in 0..s_x {
            for by in 0..s_y {
                let plus = !first;
                first = false;
                if plus {
                    target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
                }
                target.set_paint(eff_paint);
                for &(tx, tw) in eff_xs.iter().skip(bx).step_by(s_x) {
                    for &(ty, th) in eff_ys.iter().skip(by).step_by(s_y) {
                        target.fill_rect(&KurboRect::new(tx, ty, tx + tw, ty + th));
                    }
                }
                if plus {
                    target.pop_layer();
                }
            }
        }
        target.pop_layer();
    }
    *tile_budget = tile_budget.saturating_sub(eff_xs.len().saturating_mul(eff_ys.len()));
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

/// 2D 瓦片预检：处理双轴亚像素无缝均值填充、计算可见网格并在截断或预算溢出时整带均色回退。
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_2d_tiles(
    target: &mut vello_gpu::Scene,
    resolve_avg: impl FnOnce() -> AlphaColor<Srgb>,
    origin_rect: KurboRect,
    primary_tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    cull_rect: KurboRect,
    phys_tile_w: f64,
    phys_tile_h: f64,
    seamless_x: bool,
    seamless_y: bool,
    paint_scale: PaintScale,
    item_transform: Affine,
    cost_per_tile: usize,
    tile_budget: &mut usize,
) -> Option<(AxisTiles, AxisTiles, (usize, usize))> {
    let tile_w = primary_tile.width();
    let tile_h = primary_tile.height();
    let full_x = AxisTiles::full(cull_rect.x0, cull_rect.width());
    let full_y = AxisTiles::full(cull_rect.y0, cull_rect.height());
    if phys_tile_w < SUBPIXEL_REPEAT_THRESHOLD && phys_tile_h < SUBPIXEL_REPEAT_THRESHOLD {
        if seamless_x && seamless_y {
            *tile_budget = tile_budget.saturating_sub(1);
            target.set_paint(resolve_avg());
            target.fill_rect(&cull_rect);
            return None;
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
            fill_solid_bands(
                target,
                resolve_avg(),
                &full_x,
                &ys,
                cull_rect,
                paint_scale,
                item_transform,
                tile_budget,
            );
            return None;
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
            fill_solid_bands(
                target,
                resolve_avg(),
                &xs,
                &full_y,
                cull_rect,
                paint_scale,
                item_transform,
                tile_budget,
            );
            return None;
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
        return None;
    }
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let total = xs.spans.len().saturating_mul(ys.spans.len());
    // 单瓦片多叶计划（`cost_per_tile > 1`，如 `RepeatingConicSweepFan`/`Layered`/居中圆锥/环带）
    // 在帧预算耗尽（`limit == 1`）时也必须受 `total * cost_per_tile <= limit` 约束并退化为均色单矩形；
    // 单瓦片单叶计划（`cost_per_tile == 1`）因 `1 * 1 <= limit` 自然保留至少 1 块瓦片。
    if xs.truncated || ys.truncated || total.saturating_mul(cost_per_tile.max(1)) > limit {
        fill_solid_bands(
            target,
            resolve_avg(),
            &xs,
            &ys,
            cull_rect,
            paint_scale,
            item_transform,
            tile_budget,
        );
        return None;
    }
    let Some(strides) =
        compute_tile_grid_strides(&xs.spans, &ys.spans, paint_scale, item_transform)
    else {
        fill_solid_bands(
            target,
            resolve_avg(),
            &xs,
            &ys,
            cull_rect,
            paint_scale,
            item_transform,
            tile_budget,
        );
        return None;
    };
    Some((xs, ys, strides))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_tiled_image_layer(
    target: &mut vello_gpu::Scene,
    image: &BackgroundImageLayer,
    built: &BuiltGradient,
    opacity: f32,
    origin_rect: KurboRect,
    primary_tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    cull_rect: KurboRect,
    paint_scale: PaintScale,
    item_transform: Affine,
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

    let try_fold_subpixel_linear_axis = |target: &mut vello_gpu::Scene,
                                         axis: LinearAxis,
                                         resolve_avg: &dyn Fn() -> AlphaColor<Srgb>,
                                         tile_budget: &mut usize|
     -> bool {
        match axis {
            LinearAxis::Horizontal if seamless_x && phys_tile_w < SUBPIXEL_REPEAT_THRESHOLD => {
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
                    fill_solid_bands(
                        target,
                        avg,
                        &full_x,
                        &ys,
                        cull_rect,
                        paint_scale,
                        item_transform,
                        tile_budget,
                    );
                }
                true
            }
            LinearAxis::Vertical if seamless_y && phys_tile_h < SUBPIXEL_REPEAT_THRESHOLD => {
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
                    fill_solid_bands(
                        target,
                        avg,
                        &xs,
                        &full_y,
                        cull_rect,
                        paint_scale,
                        item_transform,
                        tile_budget,
                    );
                }
                true
            }
            _ => false,
        }
    };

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
            fill_solid_bands(
                target,
                *paint,
                &xs,
                &ys,
                cull_rect,
                paint_scale,
                item_transform,
                tile_budget,
            );
        }
        BuiltGradient::AdaptiveSubdiv(plan) => {
            let axis_opt = match *plan {
                AdaptivePlan::LinearBands { axis } => axis,
                AdaptivePlan::ProjectedLinear1D { axis } => Some(axis),
                _ => None,
            };
            if let Some(axis) = axis_opt {
                if try_fold_subpixel_linear_axis(
                    target,
                    axis,
                    &|| compute_tile_average(image, primary_tile, opacity),
                    tile_budget,
                ) {
                    return;
                }
                let collapse_inv = match axis {
                    LinearAxis::Horizontal if seamless_y => Some((
                        tile_positions(
                            primary_tile.x0,
                            tile_w,
                            origin_rect.x0,
                            origin_rect.x1,
                            cull_rect.x0,
                            cull_rect.x1,
                            repeat.x,
                        ),
                        full_y,
                    )),
                    LinearAxis::Vertical if seamless_x => Some((
                        full_x,
                        tile_positions(
                            primary_tile.y0,
                            tile_h,
                            origin_rect.y0,
                            origin_rect.y1,
                            cull_rect.y0,
                            cull_rect.y1,
                            repeat.y,
                        ),
                    )),
                    _ => None,
                };
                if let Some((xs, ys)) = collapse_inv {
                    if xs.spans.is_empty() || ys.spans.is_empty() {
                        return;
                    }
                    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
                    let total = xs.spans.len().saturating_mul(ys.spans.len());
                    if xs.truncated || ys.truncated || total > limit {
                        fill_solid_bands(
                            target,
                            compute_tile_average(image, primary_tile, opacity),
                            &xs,
                            &ys,
                            cull_rect,
                            paint_scale,
                            item_transform,
                            tile_budget,
                        );
                        return;
                    }
                    let Some(strides) = compute_tile_grid_strides(
                        &xs.spans,
                        &ys.spans,
                        paint_scale,
                        item_transform,
                    ) else {
                        fill_solid_bands(
                            target,
                            compute_tile_average(image, primary_tile, opacity),
                            &xs,
                            &ys,
                            cull_rect,
                            paint_scale,
                            item_transform,
                            tile_budget,
                        );
                        return;
                    };
                    emit_adaptive_tiles(
                        target,
                        *plan,
                        image,
                        primary_tile,
                        opacity,
                        paint_scale,
                        strides,
                        cull_rect,
                        &xs.spans,
                        &ys.spans,
                        tile_budget,
                    );
                    return;
                }
            }
            let cost_per_tile = plan.cost_per_tile(image, primary_tile);
            if let Some((xs, ys, strides)) = prepare_2d_tiles(
                target,
                || compute_tile_average(image, primary_tile, opacity),
                origin_rect,
                primary_tile,
                repeat,
                cull_rect,
                phys_tile_w,
                phys_tile_h,
                seamless_x,
                seamless_y,
                paint_scale,
                item_transform,
                cost_per_tile,
                tile_budget,
            ) {
                emit_adaptive_tiles(
                    target,
                    *plan,
                    image,
                    primary_tile,
                    opacity,
                    paint_scale,
                    strides,
                    cull_rect,
                    &xs.spans,
                    &ys.spans,
                    tile_budget,
                );
            }
        }
        BuiltGradient::Bands1D {
            axis,
            p0,
            p1,
            extend,
            stops,
            cs,
            hue,
        } => {
            if try_fold_subpixel_linear_axis(
                target,
                *axis,
                &|| compute_tile_average(image, primary_tile, opacity),
                tile_budget,
            ) {
                return;
            }
            let collapse_inv = match *axis {
                LinearAxis::Horizontal if seamless_y => Some((
                    tile_positions(
                        primary_tile.x0,
                        tile_w,
                        origin_rect.x0,
                        origin_rect.x1,
                        cull_rect.x0,
                        cull_rect.x1,
                        repeat.x,
                    ),
                    full_y,
                )),
                LinearAxis::Vertical if seamless_x => Some((
                    full_x,
                    tile_positions(
                        primary_tile.y0,
                        tile_h,
                        origin_rect.y0,
                        origin_rect.y1,
                        cull_rect.y0,
                        cull_rect.y1,
                        repeat.y,
                    ),
                )),
                _ => None,
            };
            if let Some((xs, ys)) = collapse_inv {
                if xs.spans.is_empty() || ys.spans.is_empty() {
                    return;
                }
                let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
                let total = xs.spans.len().saturating_mul(ys.spans.len());
                if xs.truncated
                    || ys.truncated
                    || total > limit
                    || compute_tile_grid_strides(&xs.spans, &ys.spans, paint_scale, item_transform)
                        .is_none()
                {
                    fill_solid_bands(
                        target,
                        compute_tile_average(image, primary_tile, opacity),
                        &xs,
                        &ys,
                        cull_rect,
                        paint_scale,
                        item_transform,
                        tile_budget,
                    );
                    return;
                }
                emit_stops_1d_tiles(
                    target,
                    primary_tile,
                    *axis,
                    *p0,
                    *p1,
                    *extend,
                    stops,
                    *cs,
                    *hue,
                    paint_scale,
                    cull_rect,
                    &xs.spans,
                    &ys.spans,
                    tile_budget,
                );
                return;
            }
            if let Some((xs, ys, _)) = prepare_2d_tiles(
                target,
                || compute_tile_average(image, primary_tile, opacity),
                origin_rect,
                primary_tile,
                repeat,
                cull_rect,
                phys_tile_w,
                phys_tile_h,
                seamless_x,
                seamless_y,
                paint_scale,
                item_transform,
                1,
                tile_budget,
            ) {
                emit_stops_1d_tiles(
                    target,
                    primary_tile,
                    *axis,
                    *p0,
                    *p1,
                    *extend,
                    stops,
                    *cs,
                    *hue,
                    paint_scale,
                    cull_rect,
                    &xs.spans,
                    &ys.spans,
                    tile_budget,
                );
            }
        }
        BuiltGradient::Layered {
            base_paint,
            overlay,
            avg_color,
        } => {
            let resolve_avg =
                || avg_color.unwrap_or_else(|| compute_tile_average(image, primary_tile, opacity));
            if let Some((xs, ys, strides)) = prepare_2d_tiles(
                target,
                resolve_avg,
                origin_rect,
                primary_tile,
                repeat,
                cull_rect,
                phys_tile_w,
                phys_tile_h,
                seamless_x,
                seamless_y,
                paint_scale,
                item_transform,
                overlay.cost_per_tile(),
                tile_budget,
            ) {
                emit_overlay_tiles(
                    target,
                    base_paint,
                    overlay,
                    primary_tile,
                    cull_rect,
                    paint_scale,
                    strides,
                    &xs.spans,
                    &ys.spans,
                    tile_budget,
                );
            }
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
                if xs.truncated || ys.truncated || total > limit {
                    fill_solid_bands(
                        target,
                        resolve_avg(),
                        xs,
                        ys,
                        cull_rect,
                        paint_scale,
                        item_transform,
                        tile_budget,
                    );
                    return;
                }
                let Some(strides) =
                    compute_tile_grid_strides(&xs.spans, &ys.spans, paint_scale, item_transform)
                else {
                    fill_solid_bands(
                        target,
                        resolve_avg(),
                        xs,
                        ys,
                        cull_rect,
                        paint_scale,
                        item_transform,
                        tile_budget,
                    );
                    return;
                };
                emit_gradient_tiles(
                    target,
                    cull_rect,
                    gradient,
                    *paint_transform,
                    primary_tile,
                    strides,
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
                if try_fold_subpixel_linear_axis(target, fast.axis, &resolve_avg, tile_budget) {
                    return;
                }
                match fast.axis {
                    LinearAxis::Horizontal => {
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
                            emit_1d_repeat_strips(
                                target,
                                rep_grad,
                                rep_xf,
                                cull_rect,
                                &ys,
                                true,
                                paint_scale,
                                item_transform,
                                tile_budget,
                            );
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
                            emit_1d_repeat_strips(
                                target,
                                rep_grad,
                                rep_xf,
                                cull_rect,
                                &xs,
                                false,
                                paint_scale,
                                item_transform,
                                tile_budget,
                            );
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
            if let Some((xs, ys, strides)) = prepare_2d_tiles(
                target,
                resolve_avg,
                origin_rect,
                primary_tile,
                repeat,
                cull_rect,
                phys_tile_w,
                phys_tile_h,
                seamless_x,
                seamless_y,
                paint_scale,
                item_transform,
                1,
                tile_budget,
            ) {
                emit_gradient_tiles(
                    target,
                    cull_rect,
                    gradient,
                    *paint_transform,
                    primary_tile,
                    strides,
                    &xs.spans,
                    &ys.spans,
                    tile_budget,
                );
            }
        }
    }
}

/// 按给定渐变与 tile 尺寸惰性计算 tile 真实面积均值（供平铺预算溢出与 2D 亚像素回退共享同一实现）。
fn compute_tile_average(
    image: &BackgroundImageLayer,
    tile: KurboRect,
    opacity: f32,
) -> AlphaColor<Srgb> {
    let w = tile.width();
    let h = tile.height();
    match image {
        BackgroundImageLayer::None => AlphaColor::<Srgb>::TRANSPARENT,
        BackgroundImageLayer::LinearGradient {
            repeating,
            direction,
            interpolation,
            stops,
        } => {
            let (dx, dy) = resolve_linear_dir(*direction, w, h);
            let axis_len = (w * dx).abs() + (h * dy).abs();
            if !axis_len.is_finite() || axis_len <= 0.0 {
                return last_stop_rgba(stops, opacity);
            }
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let Some(entries) = resolve_author_entries(stops, axis_len, false, opacity) else {
                return AlphaColor::<Srgb>::TRANSPARENT;
            };
            average_linear_tile_2d(&entries, *repeating, w, h, dx, dy, axis_len, cs, hue)
        }
        BackgroundImageLayer::RadialGradient {
            repeating,
            shape,
            size,
            center,
            interpolation,
            stops,
        } => {
            let (cx, cy, rx, ry) = resolve_radial_geom(*shape, *size, *center, tile);
            if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
                return last_stop_rgba(stops, opacity);
            }
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let Some(entries) = resolve_author_entries(stops, rx, false, opacity) else {
                return AlphaColor::<Srgb>::TRANSPARENT;
            };
            average_radial_tile_2d(&entries, *repeating, tile, cx, cy, rx, ry, cs, hue)
        }
        BackgroundImageLayer::ConicGradient {
            repeating,
            from_angle,
            center,
            interpolation,
            stops,
        } => {
            let cx = tile.x0 + center.x.resolve_px_f64(w);
            let cy = tile.y0 + center.y.resolve_px_f64(h);
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let Some(entries) = resolve_author_entries(stops, 1.0, true, opacity) else {
                return AlphaColor::<Srgb>::TRANSPARENT;
            };
            average_conic_tile_2d(
                &entries,
                *repeating,
                tile,
                cx,
                cy,
                from_angle.to_f64_deg(),
                cs,
                hue,
            )
        }
    }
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

#[cfg(test)]
#[path = "tests/gradient_tests.rs"]
mod tests;

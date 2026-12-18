//! CSS 背景渐变与多图层背景绘制原语（`linear-gradient`、`radial-gradient`、`conic-gradient`、
//! `repeating-*`、`background-size`、`background-position`、`background-repeat`、`background-origin`、
//! `background-clip` 含 `background-clip: text`）。
//!
//! 全部背景底色与图像图层按 CSS Backgrounds 3 声明逆序在单阶段内统一编码：
//! - 盒裁剪图层直接按各自 `border-box`/`padding-box`/`content-box` 裁剪绘制；
//! - 连续的 `background-clip: text` 图层合批进单次 `vello_gpu` 隔离 `Compose::SrcIn` 字形蒙版层，
//!   既严格维持混合裁剪时的 CSS 图层堆叠顺序，又避免按 tile 重复提交字形。

use std::f64::consts::PI;

use vello_gpu::color::{
    AlphaColor, ColorSpaceTag, DynamicColor, Flags, HueDirection, Missing, Srgb,
};
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::{
    BlendMode, ColorStop, ColorStops, Compose, Extend, Gradient, GradientKind, Mix,
    RadialGradientPosition, SweepGradientPosition,
};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, FixedPercent, GradientColorInterpolation, GradientColorSpace,
    GradientHueDirection, GradientStopColor, GradientStopItem, GradientStopPos, LengthPercentage,
    LengthPercentageOrAuto, LinearGradientDirection, RadialExtent, RadialShape, RadialSize,
};

use crate::scene::{PaintVisuals, ResolvedStyle};

use super::shape::{CornerRadii, build_rounded_rect_path, inset_rect};
use super::{color, push_self_overflow_clip, with_opacity};

/// 单帧所有背景图层共享的最大 tile 绘制预算，防止多层小尺寸 2D 渐变放大为帧级 CPU/GPU DoS。
pub(super) const MAX_FRAME_BG_TILES: usize = 65_536;
const MAX_LAYER_BG_TILES: usize = 16_384;
const MAX_REPEAT_TILES_PER_AXIS: i64 = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinearAxis {
    /// 沿 X 变化、沿 Y 恒定（如 `90deg` / `270deg` / `to right` / `to left`）。
    Horizontal,
    /// 沿 Y 变化、沿 X 恒定（如 `0deg` / `180deg` / `to top` / `to bottom`）。
    Vertical,
}

struct LinearFastPath {
    axis: LinearAxis,
    /// 非重复轴对齐线性渐变将 `[0, 1]` 裁剪规范化后的 `Extend::Repeat` 渐变，用于单次绘制整条重复轴。
    tile_repeat_gradient: Option<Box<Gradient>>,
}

enum BuiltGradient {
    Solid(AlphaColor<Srgb>),
    Gradient {
        gradient: Box<Gradient>,
        paint_transform: Affine,
        linear_fast: Option<LinearFastPath>,
        avg_color: AlphaColor<Srgb>,
    },
}

enum BgLayerOp {
    Color {
        rgba: [u8; 4],
        clip: BackgroundBoxVal,
    },
    Image {
        built: BuiltGradient,
        origin_rect: KurboRect,
        primary_tile: KurboRect,
        repeat: BackgroundRepeatLayer,
        clip: BackgroundBoxVal,
    },
}

impl BgLayerOp {
    const fn clip(&self) -> BackgroundBoxVal {
        match self {
            Self::Color { clip, .. } | Self::Image { clip, .. } => *clip,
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

            let Some(built) = build_gradient_paint(image, primary_tile, opacity) else {
                continue;
            };
            ops.push(BgLayerOp::Image {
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
                        built,
                        origin_rect,
                        primary_tile,
                        repeat,
                        ..
                    } => {
                        paint_tiled_image_layer(
                            target,
                            built,
                            *origin_rect,
                            *primary_tile,
                            *repeat,
                            text_cull,
                            tile_budget,
                        );
                    }
                }
            }
            target.pop_layer();
            target.pop_layer();
            if self_clipped {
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
                    built,
                    *origin_rect,
                    *primary_tile,
                    *repeat,
                    cull_rect,
                    tile_budget,
                );
                target.pop_clip();
            }
        }
    }
}

fn paint_tiled_image_layer(
    target: &mut vello_gpu::Scene,
    built: &BuiltGradient,
    origin_rect: KurboRect,
    primary_tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    cull_rect: KurboRect,
    tile_budget: &mut usize,
) {
    if *tile_budget == 0 || cull_rect.width() <= 0.0 || cull_rect.height() <= 0.0 {
        return;
    }
    let tile_w = primary_tile.width();
    let tile_h = primary_tile.height();
    let seamless_x = matches!(
        repeat.x,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );
    let seamless_y = matches!(
        repeat.y,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );

    match built {
        BuiltGradient::Solid(paint) => {
            if seamless_x && seamless_y {
                *tile_budget = tile_budget.saturating_sub(1);
                target.set_paint(*paint);
                target.fill_rect(&cull_rect);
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
            let ys = tile_positions(
                primary_tile.y0,
                tile_h,
                origin_rect.y0,
                origin_rect.y1,
                cull_rect.y0,
                cull_rect.y1,
                repeat.y,
            );
            let limit = (*tile_budget).min(MAX_LAYER_BG_TILES);
            let mut emitted = 0usize;
            target.set_paint(*paint);
            'solid: for &(tx, tw) in &xs {
                for &(ty, th) in &ys {
                    if emitted >= limit {
                        break 'solid;
                    }
                    emitted += 1;
                    target.fill_rect(&KurboRect::new(tx, ty, tx + tw, ty + th));
                }
            }
            *tile_budget = tile_budget.saturating_sub(emitted);
        }
        BuiltGradient::Gradient {
            gradient,
            paint_transform,
            linear_fast,
            avg_color,
        } => {
            // 1D 轴对齐线性渐变合批：
            // - 平行轴无缝重复且存在 `Extend::Repeat` 规范化渐变时，整条平行轴仅 1 次 `fill_rect`；
            // - 垂直不变轴无缝重复时直接拉满整条裁剪带，避免按 `xs × ys` 二维展开。
            if let Some(fast) = linear_fast {
                match fast.axis {
                    LinearAxis::Horizontal => {
                        if seamless_x && let Some(rep_grad) = fast.tile_repeat_gradient.as_deref() {
                            if seamless_y {
                                *tile_budget = tile_budget.saturating_sub(1);
                                target.set_paint(rep_grad.clone());
                                target.fill_rect(&cull_rect);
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
                            let limit = (*tile_budget).min(MAX_LAYER_BG_TILES);
                            let mut emitted = 0usize;
                            target.set_paint(rep_grad.clone());
                            for &(ty, th) in &ys {
                                if emitted >= limit {
                                    break;
                                }
                                emitted += 1;
                                target.fill_rect(&KurboRect::new(
                                    cull_rect.x0,
                                    ty,
                                    cull_rect.x1,
                                    ty + th,
                                ));
                            }
                            *tile_budget = tile_budget.saturating_sub(emitted);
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
                            emit_gradient_tiles(
                                target,
                                gradient,
                                *paint_transform,
                                primary_tile,
                                &xs,
                                &[(cull_rect.y0, cull_rect.height())],
                                tile_budget,
                            );
                            return;
                        }
                    }
                    LinearAxis::Vertical => {
                        if seamless_y && let Some(rep_grad) = fast.tile_repeat_gradient.as_deref() {
                            if seamless_x {
                                *tile_budget = tile_budget.saturating_sub(1);
                                target.set_paint(rep_grad.clone());
                                target.fill_rect(&cull_rect);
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
                            let limit = (*tile_budget).min(MAX_LAYER_BG_TILES);
                            let mut emitted = 0usize;
                            target.set_paint(rep_grad.clone());
                            for &(tx, tw) in &xs {
                                if emitted >= limit {
                                    break;
                                }
                                emitted += 1;
                                target.fill_rect(&KurboRect::new(
                                    tx,
                                    cull_rect.y0,
                                    tx + tw,
                                    cull_rect.y1,
                                ));
                            }
                            *tile_budget = tile_budget.saturating_sub(emitted);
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
                            emit_gradient_tiles(
                                target,
                                gradient,
                                *paint_transform,
                                primary_tile,
                                &[(cull_rect.x0, cull_rect.width())],
                                &ys,
                                tile_budget,
                            );
                            return;
                        }
                    }
                }
            }

            // 亚像素 2D 无缝平铺（如 `background-size: 0.02px 0.02px` 的径向/斜向/圆锥渐变）已低于
            // 物理像素分辨极限：按插值色空间的预乘均色单次绘制，避免无界平铺与半盒截断。
            if seamless_x && seamless_y && (tile_w < 0.5 || tile_h < 0.5) {
                *tile_budget = tile_budget.saturating_sub(1);
                target.set_paint(*avg_color);
                target.fill_rect(&cull_rect);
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
            let ys = tile_positions(
                primary_tile.y0,
                tile_h,
                origin_rect.y0,
                origin_rect.y1,
                cull_rect.y0,
                cull_rect.y1,
                repeat.y,
            );
            emit_gradient_tiles(
                target,
                gradient,
                *paint_transform,
                primary_tile,
                &xs,
                &ys,
                tile_budget,
            );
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
    let limit = (*tile_budget).min(MAX_LAYER_BG_TILES);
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
            let tile_xf = if dx.abs() <= 1e-6 && dy.abs() <= 1e-6 {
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
) -> Vec<(f64, f64)> {
    if tile_size <= 1e-4 || cull_max <= cull_min {
        return Vec::new();
    }
    match axis {
        BackgroundRepeatAxis::NoRepeat => {
            if tile_origin + tile_size <= cull_min || tile_origin >= cull_max {
                Vec::new()
            } else {
                vec![(tile_origin, tile_size)]
            }
        }
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round => {
            let first = ((cull_min - tile_origin) / tile_size).floor() as i64;
            let last = ((cull_max - tile_origin) / tile_size).ceil() as i64 - 1;
            if last < first {
                return Vec::new();
            }
            let count = last
                .saturating_sub(first)
                .saturating_add(1)
                .min(MAX_REPEAT_TILES_PER_AXIS);
            (0..count)
                .map(|i| {
                    let idx = first.saturating_add(i);
                    (tile_origin + (idx as f64) * tile_size, tile_size)
                })
                .collect()
        }
        BackgroundRepeatAxis::Space => {
            let origin_span = (origin_max - origin_min).max(0.0);
            let n = (origin_span / tile_size).floor() as i64;
            if n <= 1 {
                if tile_origin + tile_size <= cull_min || tile_origin >= cull_max {
                    Vec::new()
                } else {
                    vec![(tile_origin, tile_size)]
                }
            } else {
                let gap = (origin_span - (n as f64) * tile_size) / ((n - 1) as f64);
                let step = tile_size + gap;
                let k_first = ((cull_min - origin_min - tile_size) / step).floor() as i64 + 1;
                let k_last = ((cull_max - origin_min) / step).ceil() as i64 - 1;
                if k_last < k_first {
                    return Vec::new();
                }
                let count = k_last
                    .saturating_sub(k_first)
                    .saturating_add(1)
                    .min(MAX_REPEAT_TILES_PER_AXIS);
                (0..count)
                    .map(|i| {
                        let k = k_first.saturating_add(i);
                        (origin_min + (k as f64) * step, tile_size)
                    })
                    .filter(|&(pos, sz)| pos + sz > cull_min && pos < cull_max)
                    .collect()
            }
        }
    }
}

fn map_color_space(cs: GradientColorSpace) -> ColorSpaceTag {
    match cs {
        GradientColorSpace::Default | GradientColorSpace::Srgb => ColorSpaceTag::Srgb,
        GradientColorSpace::SrgbLinear => ColorSpaceTag::LinearSrgb,
        GradientColorSpace::DisplayP3 => ColorSpaceTag::DisplayP3,
        GradientColorSpace::A98Rgb => ColorSpaceTag::A98Rgb,
        GradientColorSpace::ProphotoRgb => ColorSpaceTag::ProphotoRgb,
        GradientColorSpace::Rec2020 => ColorSpaceTag::Rec2020,
        GradientColorSpace::Lab => ColorSpaceTag::Lab,
        GradientColorSpace::Oklab => ColorSpaceTag::Oklab,
        GradientColorSpace::XyzD50 => ColorSpaceTag::XyzD50,
        GradientColorSpace::XyzD65 => ColorSpaceTag::XyzD65,
        GradientColorSpace::Hsl => ColorSpaceTag::Hsl,
        GradientColorSpace::Hwb => ColorSpaceTag::Hwb,
        GradientColorSpace::Lch => ColorSpaceTag::Lch,
        GradientColorSpace::Oklch => ColorSpaceTag::Oklch,
    }
}

fn map_hue_direction(dir: GradientHueDirection) -> HueDirection {
    match dir {
        GradientHueDirection::Shorter => HueDirection::Shorter,
        GradientHueDirection::Longer => HueDirection::Longer,
        GradientHueDirection::Increasing => HueDirection::Increasing,
        GradientHueDirection::Decreasing => HueDirection::Decreasing,
    }
}

/// 将类型化渐变色标转为无损 `DynamicColor`（保留宽色域空间与 CSS Color 4 `none` 缺失分量）。
fn to_dynamic_color(c: GradientStopColor, opacity: f32) -> DynamicColor {
    if let Some((space, ch, alpha)) = c.wide_components() {
        let cs = map_color_space(space);
        let mut missing = Missing::EMPTY;
        if ch[0].is_none() {
            missing.insert(0);
        }
        if ch[1].is_none() {
            missing.insert(1);
        }
        if ch[2].is_none() {
            missing.insert(2);
        }
        let a = match alpha {
            Some(v) => (v * opacity).clamp(0.0, 1.0),
            None => {
                missing.insert(3);
                0.0
            }
        };
        DynamicColor {
            cs,
            flags: Flags::from_missing(missing),
            components: [
                ch[0].unwrap_or(0.0),
                ch[1].unwrap_or(0.0),
                ch[2].unwrap_or(0.0),
                a,
            ],
        }
    } else {
        let rgba = with_opacity(c.to_rgba8().0, opacity);
        DynamicColor::from_alpha_color(color(rgba))
    }
}

fn build_gradient_paint(
    image: &BackgroundImageLayer,
    tile: KurboRect,
    opacity: f32,
) -> Option<BuiltGradient> {
    match image {
        BackgroundImageLayer::None => None,
        BackgroundImageLayer::LinearGradient {
            repeating,
            direction,
            interpolation,
            stops,
        } => build_linear(*repeating, *direction, *interpolation, stops, tile, opacity),
        BackgroundImageLayer::RadialGradient {
            repeating,
            shape,
            size,
            center,
            interpolation,
            stops,
        } => build_radial(
            *repeating,
            *shape,
            *size,
            *center,
            *interpolation,
            stops,
            tile,
            opacity,
        ),
        BackgroundImageLayer::ConicGradient {
            repeating,
            from_angle,
            center,
            interpolation,
            stops,
        } => build_conic(
            *repeating,
            *from_angle,
            *center,
            *interpolation,
            stops,
            tile,
            opacity,
        ),
    }
}

fn build_linear(
    repeating: bool,
    direction: LinearGradientDirection,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
    opacity: f32,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let (dx, dy) = match direction {
        LinearGradientDirection::Angle(deg) => {
            let rad = deg.to_f64_deg().to_radians();
            (rad.sin(), -rad.cos())
        }
        LinearGradientDirection::ToTop => (0.0, -1.0),
        LinearGradientDirection::ToBottom => (0.0, 1.0),
        LinearGradientDirection::ToLeft => (-1.0, 0.0),
        LinearGradientDirection::ToRight => (1.0, 0.0),
        LinearGradientDirection::ToTopRight => norm_dir(h, -w),
        LinearGradientDirection::ToTopLeft => norm_dir(-h, -w),
        LinearGradientDirection::ToBottomRight => norm_dir(h, w),
        LinearGradientDirection::ToBottomLeft => norm_dir(-h, w),
    };
    let axis_len = (w * dx).abs() + (h * dy).abs();
    if axis_len <= 1e-6 {
        return last_stop_solid(raw_stops, opacity);
    }
    let cs = map_color_space(interpolation.color_space);
    let hue = map_hue_direction(interpolation.hue_direction);
    let resolved = resolve_stops(raw_stops, axis_len, false, cs, hue, opacity)?;
    if resolved.len() == 1 {
        return Some(BuiltGradient::Solid(resolved[0].1.to_alpha_color::<Srgb>()));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let (norm_stops, t0, t1, extend) = if repeating {
        let span = last_t - first_t;
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(
                resolved.last()?.1.to_alpha_color::<Srgb>(),
            ));
        }
        (
            renormalize_stops(&resolved, first_t, last_t),
            first_t,
            last_t,
            Extend::Repeat,
        )
    } else if first_t < 0.0 || last_t > 1.0 {
        let lo = first_t.min(0.0);
        let hi = last_t.max(1.0);
        (renormalize_stops(&resolved, lo, hi), lo, hi, Extend::Pad)
    } else {
        (to_color_stops(&resolved), 0.0, 1.0, Extend::Pad)
    };

    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let base_sx = cx - dx * axis_len * 0.5;
    let base_sy = cy - dy * axis_len * 0.5;
    let start = KurboPoint::new(base_sx + dx * axis_len * t0, base_sy + dy * axis_len * t0);
    let end = KurboPoint::new(base_sx + dx * axis_len * t1, base_sy + dy * axis_len * t1);

    let mut gradient = Gradient::new_linear(start, end).with_stops(norm_stops);
    gradient.extend = extend;
    gradient.interpolation_cs = cs;
    gradient.hue_direction = hue;

    let axis = if dy.abs() <= 1e-9 {
        Some(LinearAxis::Horizontal)
    } else if dx.abs() <= 1e-9 {
        Some(LinearAxis::Vertical)
    } else {
        None
    };
    let linear_fast = axis.map(|axis| {
        let tile_repeat_gradient = if !repeating {
            let unit_stops = clip_stops_to_range(&resolved, 0.0, 1.0, cs, hue);
            let unit_start = KurboPoint::new(base_sx, base_sy);
            let unit_end = KurboPoint::new(base_sx + dx * axis_len, base_sy + dy * axis_len);
            let mut rep =
                Gradient::new_linear(unit_start, unit_end).with_stops(to_color_stops(&unit_stops));
            rep.extend = Extend::Repeat;
            rep.interpolation_cs = cs;
            rep.hue_direction = hue;
            Some(Box::new(rep))
        } else {
            None
        };
        LinearFastPath {
            axis,
            tile_repeat_gradient,
        }
    });
    let avg_color = average_stop_color(&resolved, cs, hue);

    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform: Affine::IDENTITY,
        linear_fast,
        avg_color,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_radial(
    repeating: bool,
    shape: RadialShape,
    size: RadialSize,
    center: zenui_style::cascade::ObjectPositionVal,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
    opacity: f32,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let cx = tile.x0 + f64::from(center.x.resolve_px(w as f32));
    let cy = tile.y0 + f64::from(center.y.resolve_px(h as f32));
    let dx_min = (cx - tile.x0).abs().min((tile.x1 - cx).abs());
    let dx_max = (cx - tile.x0).abs().max((tile.x1 - cx).abs());
    let dy_min = (cy - tile.y0).abs().min((tile.y1 - cy).abs());
    let dy_max = (cy - tile.y0).abs().max((tile.y1 - cy).abs());

    let (rx, ry) = match size {
        RadialSize::CircleRadius(r) => {
            let v = f64::from(r.to_f32_px()).max(0.0);
            (v, v)
        }
        RadialSize::EllipseRadii(rx_lp, ry_lp) => (
            f64::from(rx_lp.resolve_px(w as f32)).max(0.0),
            f64::from(ry_lp.resolve_px(h as f32)).max(0.0),
        ),
        RadialSize::Extent(extent) => match shape {
            RadialShape::Circle => {
                let r = match extent {
                    RadialExtent::ClosestSide => dx_min.min(dy_min),
                    RadialExtent::FarthestSide => dx_max.max(dy_max),
                    RadialExtent::ClosestCorner => dx_min.hypot(dy_min),
                    RadialExtent::FarthestCorner => dx_max.hypot(dy_max),
                };
                (r, r)
            }
            RadialShape::Ellipse => {
                let s2 = std::f64::consts::SQRT_2;
                match extent {
                    RadialExtent::ClosestSide => (dx_min, dy_min),
                    RadialExtent::FarthestSide => (dx_max, dy_max),
                    RadialExtent::ClosestCorner => (dx_min * s2, dy_min * s2),
                    RadialExtent::FarthestCorner => (dx_max * s2, dy_max * s2),
                }
            }
        },
    };
    if rx <= 1e-6 || ry <= 1e-6 {
        return last_stop_solid(raw_stops, opacity);
    }

    let cs = map_color_space(interpolation.color_space);
    let hue = map_hue_direction(interpolation.hue_direction);
    let resolved = resolve_stops(raw_stops, rx, false, cs, hue, opacity)?;
    if resolved.len() == 1 {
        return Some(BuiltGradient::Solid(resolved[0].1.to_alpha_color::<Srgb>()));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let (norm_stops, start_r, end_r, extend) = if repeating {
        let span = last_t - first_t;
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(
                resolved.last()?.1.to_alpha_color::<Srgb>(),
            ));
        }
        let mut lo = first_t;
        let mut hi = last_t;
        if lo < 0.0 {
            let shift = (-lo / span).ceil() * span;
            lo += shift;
            hi += shift;
        }
        (
            renormalize_stops(&resolved, first_t, last_t),
            lo,
            hi,
            Extend::Repeat,
        )
    } else {
        // CSS Images 3：径向渐变负半径色标本身不绘制，但参与 `r = 0` 处跨越段的颜色插值；
        // 仅裁剪左端 `< 0` 区域，完整保留 `hi` 处硬切换色标供 `Extend::Pad` 外延。
        if last_t <= 0.0 {
            return Some(BuiltGradient::Solid(
                resolved.last()?.1.to_alpha_color::<Srgb>(),
            ));
        }
        let hi = last_t.max(1.0);
        if first_t < 0.0 {
            let mut clipped = Vec::with_capacity(resolved.len() + 1);
            clipped.push((0.0, eval_stop_list_at(&resolved, 0.0, cs, hue, true)));
            for &(t, c) in &resolved {
                if t > 1e-9 {
                    clipped.push((t, c));
                }
            }
            (renormalize_stops(&clipped, 0.0, hi), 0.0, hi, Extend::Pad)
        } else {
            (renormalize_stops(&resolved, 0.0, hi), 0.0, hi, Extend::Pad)
        }
    };
    let avg_color = average_stop_color(&resolved, cs, hue);

    // 用单位圆径向渐变 + 仿射缩放实现精确椭圆径向渐变（正圆时直接写圆心与半径，无需仿射变换）。
    let mut gradient = Gradient {
        kind: GradientKind::Radial(RadialGradientPosition::new_two_point(
            KurboPoint::ZERO,
            start_r as f32,
            KurboPoint::ZERO,
            end_r as f32,
        )),
        extend,
        interpolation_cs: cs,
        hue_direction: hue,
        stops: norm_stops,
        ..Default::default()
    };
    if (rx - ry).abs() <= 1e-4 {
        gradient.kind = GradientKind::Radial(RadialGradientPosition::new_two_point(
            KurboPoint::new(cx, cy),
            (start_r * rx) as f32,
            KurboPoint::new(cx, cy),
            (end_r * rx) as f32,
        ));
        return Some(BuiltGradient::Gradient {
            gradient: Box::new(gradient),
            paint_transform: Affine::IDENTITY,
            linear_fast: None,
            avg_color,
        });
    }
    let paint_transform = Affine::translate((cx, cy)) * Affine::scale_non_uniform(rx, ry);
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
        linear_fast: None,
        avg_color,
    })
}

fn build_conic(
    repeating: bool,
    from_angle: zenui_style::cascade::FixedDeg,
    center: zenui_style::cascade::ObjectPositionVal,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
    opacity: f32,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let cx = tile.x0 + f64::from(center.x.resolve_px(w as f32));
    let cy = tile.y0 + f64::from(center.y.resolve_px(h as f32));
    let cs = map_color_space(interpolation.color_space);
    let hue = map_hue_direction(interpolation.hue_direction);
    let resolved = resolve_stops(raw_stops, 1.0, true, cs, hue, opacity)?;
    if resolved.len() == 1 {
        return Some(BuiltGradient::Solid(resolved[0].1.to_alpha_color::<Srgb>()));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let (norm_stops, t0, t1, extend) = if repeating {
        let span = last_t - first_t;
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(
                resolved.last()?.1.to_alpha_color::<Srgb>(),
            ));
        }
        (
            renormalize_stops(&resolved, first_t, last_t),
            first_t,
            last_t,
            Extend::Repeat,
        )
    } else if first_t < 0.0 || last_t > 1.0 {
        let lo = first_t.min(0.0);
        let hi = last_t.max(1.0);
        (renormalize_stops(&resolved, lo, hi), lo, hi, Extend::Pad)
    } else {
        (to_color_stops(&resolved), 0.0, 1.0, Extend::Pad)
    };
    let avg_color = average_stop_color(&resolved, cs, hue);

    // `vello_gpu` 的 sweep 着色器把 `xy_to_unit_angle` 归一化到 `[0, 2π)`（+X 轴为 0，顺时针）。
    // 通过 `paint_transform` 绕圆心旋转 `(from_angle - 90°)` 把 CSS 12 点钟起始轴对齐到局部 `+X`，
    // 使 `start_angle`/`end_angle` 在 `[0, 2π)` 内连续求值，避免 `Extend::Pad` 跨 0 缝截断。
    let base_rad = (from_angle.to_f64_deg() - 90.0).to_radians();
    let paint_transform = if base_rad.abs() <= 1e-9 {
        Affine::IDENTITY
    } else {
        Affine::translate((cx, cy)) * Affine::rotate(base_rad) * Affine::translate((-cx, -cy))
    };
    let start_angle = (t0 * 2.0 * PI) as f32;
    let end_angle = (t1 * 2.0 * PI) as f32;
    let gradient = Gradient {
        kind: GradientKind::Sweep(SweepGradientPosition::new(
            KurboPoint::new(cx, cy),
            start_angle,
            end_angle,
        )),
        extend,
        interpolation_cs: cs,
        hue_direction: hue,
        stops: norm_stops,
        ..Default::default()
    };
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
        linear_fast: None,
        avg_color,
    })
}

fn norm_dir(x: f64, y: f64) -> (f64, f64) {
    let len = x.hypot(y);
    if len <= 1e-9 {
        (0.0, 1.0)
    } else {
        (x / len, y / len)
    }
}

fn last_stop_solid(raw_stops: &[GradientStopItem], opacity: f32) -> Option<BuiltGradient> {
    raw_stops.iter().rev().find_map(|item| match item {
        GradientStopItem::ColorStop { color: c, .. } => Some(BuiltGradient::Solid(
            to_dynamic_color(*c, opacity).to_alpha_color::<Srgb>(),
        )),
        GradientStopItem::Hint(_) => None,
    })
}

fn eval_stop_pos(pos: GradientStopPos, axis_len: f64, is_conic: bool) -> f64 {
    match pos {
        GradientStopPos::Length(lp) => {
            if is_conic {
                f64::from(lp.resolve_px(1.0))
            } else {
                f64::from(lp.resolve_px(axis_len as f32)) / axis_len
            }
        }
        GradientStopPos::Percent(pct) => pct.to_f64_percent() / 100.0,
        GradientStopPos::Angle(deg) => deg.to_f64_deg() / 360.0,
    }
}

/// 按 CSS Images 4 解析色标与过渡提示位置：补齐首末默认值、对色标与过渡提示统一执行
/// 单调夹紧（提示同时抬高 `max_pos`）、线性补齐中间未定位色标，并展开过渡提示为分段色标。
fn resolve_stops(
    raw: &[GradientStopItem],
    axis_len: f64,
    is_conic: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    opacity: f32,
) -> Option<Vec<(f64, DynamicColor)>> {
    struct Entry {
        pos: Option<f64>,
        color: DynamicColor,
        hint_before: Option<f64>,
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(raw.len());
    let mut pending_hint: Option<f64> = None;
    for item in raw {
        match *item {
            GradientStopItem::ColorStop { color: c, position } => {
                entries.push(Entry {
                    pos: position.map(|p| eval_stop_pos(p, axis_len, is_conic)),
                    color: to_dynamic_color(c, opacity),
                    hint_before: pending_hint.take(),
                });
            }
            GradientStopItem::Hint(h) => {
                pending_hint = Some(eval_stop_pos(h, axis_len, is_conic));
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    if entries.len() == 1 {
        let p = entries[0].pos.unwrap_or(0.0);
        return Some(vec![(p, entries[0].color)]);
    }
    entries[0].pos.get_or_insert(0.0);
    if let Some(last) = entries.last_mut() {
        last.pos.get_or_insert(1.0);
    }
    // CSS Images 4：过渡提示与显式色标位置共同参与前向单调夹紧，
    // 例如 `red 20%, 80%, blue 50%` 中 `80%` 提示将后续 `50%` 抬升至 `80%`。
    let mut max_pos = entries[0].pos.unwrap_or(0.0);
    for e in &mut entries[1..] {
        if let Some(h) = e.hint_before {
            let clamped = h.max(max_pos);
            e.hint_before = Some(clamped);
            max_pos = clamped;
        }
        if let Some(p) = e.pos {
            let clamped = p.max(max_pos);
            e.pos = Some(clamped);
            max_pos = clamped;
        }
    }
    // Step 3：线性补齐中间未定位色标。
    let mut i = 0usize;
    while i < entries.len() {
        if entries[i].pos.is_some() {
            i += 1;
            continue;
        }
        let start_idx = i - 1;
        let mut end_idx = i;
        while end_idx < entries.len() && entries[end_idx].pos.is_none() {
            end_idx += 1;
        }
        let p0 = entries[start_idx].pos.unwrap_or(0.0);
        let p1 = entries[end_idx].pos.unwrap_or(1.0);
        let steps = (end_idx - start_idx) as f64;
        for (k, entry) in entries[(start_idx + 1)..end_idx].iter_mut().enumerate() {
            entry.pos = Some(p0 + (p1 - p0) * ((k + 1) as f64 / steps));
        }
        i = end_idx + 1;
    }

    // 展开颜色过渡提示（color hint）为 7 段分段近似曲线，全程保持无损 `DynamicColor`。
    let mut out: Vec<(f64, DynamicColor)> = Vec::with_capacity(entries.len());
    for (idx, e) in entries.iter().enumerate() {
        let p1 = e.pos.unwrap_or(1.0);
        if idx > 0
            && let Some(hint_abs) = e.hint_before
        {
            let (p0, c0) = *out.last().expect("previous stop");
            let span = p1 - p0;
            if span > 1e-6 {
                let h = ((hint_abs - p0) / span).clamp(0.0, 1.0);
                if h <= 1e-4 {
                    out.push((p0, e.color));
                } else if h >= 1.0 - 1e-4 {
                    out.push((p1, c0));
                } else if (h - 0.5).abs() > 1e-3 {
                    let exp = (0.5_f64).ln() / h.ln();
                    let interp = c0.interpolate(e.color, cs, hue);
                    for s in 1..=7 {
                        let x = f64::from(s) / 8.0;
                        let t = x.powf(exp) as f32;
                        out.push((p0 + span * x, interp.eval(t)));
                    }
                }
            }
        }
        out.push((p1, e.color));
    }
    Some(out)
}

/// 在已单调色标列中求值任意位置 `t` 处的无损插值色（`t <= first` 取首色，`t >= last` 取末色）。
fn eval_stop_list_at(
    stops: &[(f64, DynamicColor)],
    t: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    prefer_right_on_tie: bool,
) -> DynamicColor {
    if stops.len() == 1 || t <= stops[0].0 {
        if prefer_right_on_tie {
            let mut idx = 0;
            while idx + 1 < stops.len() && (stops[idx + 1].0 - t).abs() <= 1e-9 {
                idx += 1;
            }
            return stops[idx].1;
        }
        return stops[0].1;
    }
    let last = stops.len() - 1;
    if t >= stops[last].0 {
        if !prefer_right_on_tie {
            let mut idx = last;
            while idx > 0 && (stops[idx - 1].0 - t).abs() <= 1e-9 {
                idx -= 1;
            }
            return stops[idx].1;
        }
        return stops[last].1;
    }
    for win in stops.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if (t - t0).abs() <= 1e-9 && !prefer_right_on_tie {
            return c0;
        }
        if t >= t0 && t <= t1 {
            let span = t1 - t0;
            if span <= 1e-9 {
                return if prefer_right_on_tie { c1 } else { c0 };
            }
            let frac = ((t - t0) / span).clamp(0.0, 1.0) as f32;
            return c0.interpolate(c1, cs, hue).eval(frac);
        }
    }
    stops[last].1
}

/// 将色标列表精确裁剪到闭区间 `[lo, hi]`，在端点处按目标色彩空间求值边界插值色。
fn clip_stops_to_range(
    resolved: &[(f64, DynamicColor)],
    lo: f64,
    hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> Vec<(f64, DynamicColor)> {
    let mut out = Vec::with_capacity(resolved.len() + 2);
    let c_lo = eval_stop_list_at(resolved, lo, cs, hue, true);
    out.push((lo, c_lo));
    for &(t, c) in resolved {
        if t > lo + 1e-9 && t < hi - 1e-9 {
            out.push((t, c));
        }
    }
    let c_hi = eval_stop_list_at(resolved, hi, cs, hue, false);
    out.push((hi, c_hi));
    out
}

/// 对 `[0, 1]` 区间做 8 点预乘均色采样，供亚像素 2D 无缝平铺回退使用。
fn average_stop_color(
    resolved: &[(f64, DynamicColor)],
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    const N: usize = 8;
    let mut pr = 0.0_f32;
    let mut pg = 0.0_f32;
    let mut pb = 0.0_f32;
    let mut pa = 0.0_f32;
    for i in 0..N {
        let t = (i as f64 + 0.5) / (N as f64);
        let c = eval_stop_list_at(resolved, t, cs, hue, true)
            .to_alpha_color::<Srgb>()
            .premultiply();
        pr += c.components[0];
        pg += c.components[1];
        pb += c.components[2];
        pa += c.components[3];
    }
    let inv = 1.0 / (N as f32);
    let a = (pa * inv).clamp(0.0, 1.0);
    if a <= 1e-6 {
        AlphaColor::<Srgb>::TRANSPARENT
    } else {
        AlphaColor::<Srgb>::new([
            (pr * inv / a).clamp(0.0, 1.0),
            (pg * inv / a).clamp(0.0, 1.0),
            (pb * inv / a).clamp(0.0, 1.0),
            a,
        ])
    }
}

fn to_color_stops(stops: &[(f64, DynamicColor)]) -> ColorStops {
    let list: Vec<ColorStop> = stops
        .iter()
        .map(|&(t, c)| ColorStop {
            offset: t.clamp(0.0, 1.0) as f32,
            color: c,
        })
        .collect();
    ColorStops::from(list.as_slice())
}

fn renormalize_stops(stops: &[(f64, DynamicColor)], lo: f64, hi: f64) -> ColorStops {
    let span = (hi - lo).max(1e-6);
    let list: Vec<ColorStop> = stops
        .iter()
        .map(|&(t, c)| ColorStop {
            offset: ((t - lo) / span).clamp(0.0, 1.0) as f32,
            color: c,
        })
        .collect();
    ColorStops::from(list.as_slice())
}

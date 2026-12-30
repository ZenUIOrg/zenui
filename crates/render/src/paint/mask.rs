//! CSS Masking 1 蒙版图层离屏光栅化（与 [`super::gradient`] 单源共用渐变求值、Oklab/Oklch 插值、
//! `size`/`position`/`repeat` 瓦片布局与帧级瓦片预算）。

use vello_common::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    MaskBoxVal, MaskClipVal,
};

use crate::scene::{MaskEffectData, PaintMatrix};

use super::PaintScale;
use super::blend::{resolve_bg_box, resolve_bg_box_checked, resolve_tile_size};
use super::gradient::paint_tiled_image_layer;
use super::gradient_build::build_gradient_paint;
use super::shape::build_rounded_rect_path;
use super::sink::{PaintExternalImage, PaintSink, PaintTextureRegion};
use super::{logical_rect, world_physical_transform};

/// 将离屏 slot 矩形经 `item_transform.inverse()` 映射回元素本地空间，用于避免渐变瓦片被视口提前裁掉。
pub(super) fn inverse_map_rect_affine(
    item_transform: Affine,
    rect: KurboRect,
) -> Option<KurboRect> {
    let inv = item_transform.inverse();
    if !inv.is_finite() {
        return None;
    }
    let corners = [
        inv * KurboPoint::new(rect.x0, rect.y0),
        inv * KurboPoint::new(rect.x1, rect.y0),
        inv * KurboPoint::new(rect.x0, rect.y1),
        inv * KurboPoint::new(rect.x1, rect.y1),
    ];
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for p in corners {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    (x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite())
        .then(|| KurboRect::new(x0, y0, x1, y1))
}

const fn mask_box_to_bg_box(b: MaskBoxVal) -> BackgroundBoxVal {
    match b {
        MaskBoxVal::PaddingBox => BackgroundBoxVal::PaddingBox,
        MaskBoxVal::ContentBox => BackgroundBoxVal::ContentBox,
        // CSS Masking 1：在普通 CSS 盒（无 SVG 参考框）上，`fill-box`/`stroke-box`/`view-box` 退化为 `border-box`。
        MaskBoxVal::BorderBox
        | MaskBoxVal::FillBox
        | MaskBoxVal::StrokeBox
        | MaskBoxVal::ViewBox => BackgroundBoxVal::BorderBox,
    }
}

const fn mask_clip_to_bg_box(c: MaskClipVal) -> Option<BackgroundBoxVal> {
    match c {
        MaskClipVal::NoClip => None,
        MaskClipVal::PaddingBox => Some(BackgroundBoxVal::PaddingBox),
        MaskClipVal::ContentBox => Some(BackgroundBoxVal::ContentBox),
        MaskClipVal::BorderBox
        | MaskClipVal::FillBox
        | MaskClipVal::StrokeBox
        | MaskClipVal::ViewBox => Some(BackgroundBoxVal::BorderBox),
    }
}

/// 将单个 CSS `mask-image` 图层 `layer_idx` 光栅化到干净的离屏图集 slot 中。
///
/// - `BackgroundImageLayer::None` 不绘制任何内容，使该槽位保持透明黑（`coverage = 0.0`），
///   随后由 WGSL `mask_composite` 严格按 `mask-composite` 算子参与多层合成；
/// - `mask-clip: no-clip` 不压入元素盒裁剪，允许蒙版覆盖溢出子元素与外阴影；
/// - `mask-clip: border-box | padding-box | content-box` 裁剪至对应圆角盒，盒外保持 `0.0` 覆盖率。
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_mask_layer_offscreen(
    mask: &MaskEffectData,
    layer_idx: usize,
    world: PaintMatrix,
    scale: f32,
    slot_base_transform: Affine,
    slot_atlas_clip: KurboRect,
    tile_budget: &mut usize,
    target: &mut impl PaintSink,
) {
    let Some(images) = mask.layers.images_typed() else {
        return;
    };
    let Some(image) = images.get(layer_idx) else {
        return;
    };
    if matches!(image, BackgroundImageLayer::None) {
        return;
    }

    let item_transform = slot_base_transform * world_physical_transform(world, scale);
    let paint_scale = PaintScale::from_affine(item_transform);
    if !paint_scale.is_invertible() || !item_transform.inverse().is_finite() {
        return;
    }

    let border_rect = logical_rect(mask.border_rect);
    let visible_local_clip = inverse_map_rect_affine(item_transform, slot_atlas_clip);

    let origins = mask.layers.origins_typed();
    let origin_val = origins[layer_idx % origins.len()];
    let clips = mask.layers.clips_typed();
    let clip_val = clips[layer_idx % clips.len()];
    let sizes = mask.layers.sizes_typed();
    let size_spec = sizes[layer_idx % sizes.len()];
    let positions = mask.layers.positions_typed();
    let pos = positions[layer_idx % positions.len()];
    let repeats = mask.layers.repeats_typed();
    let repeat: BackgroundRepeatLayer = repeats[layer_idx % repeats.len()];

    let (origin_rect, _) = resolve_bg_box(
        border_rect,
        mask.border_widths,
        mask.padding_widths,
        mask.corners,
        mask_box_to_bg_box(origin_val),
    );
    if origin_rect.width() <= 0.0 || origin_rect.height() <= 0.0 {
        return;
    }

    let box_clip = mask_clip_to_bg_box(clip_val).map(|bg_box| {
        resolve_bg_box_checked(
            border_rect,
            mask.border_widths,
            mask.padding_widths,
            mask.corners,
            bg_box,
        )
    });
    let cull_rect = match box_clip {
        Some((clip_rect, _, _)) => {
            if clip_rect.width() <= 0.0 || clip_rect.height() <= 0.0 {
                return;
            }
            visible_local_clip
                .map(|vc| clip_rect.intersect(vc))
                .unwrap_or(clip_rect)
        }
        None => visible_local_clip.unwrap_or(border_rect),
    };
    if cull_rect.width() <= 0.0 || cull_rect.height() <= 0.0 {
        return;
    }

    let (raw_w, raw_h) = resolve_tile_size(origin_rect, size_spec);
    if raw_w <= 0.0 || raw_h <= 0.0 {
        return;
    }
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
    let tile_x = origin_rect.x0 + pos.x.resolve_px_f64(origin_rect.width() - tile_w);
    let tile_y = origin_rect.y0 + pos.y.resolve_px_f64(origin_rect.height() - tile_h);
    let primary_tile = KurboRect::new(tile_x, tile_y, tile_x + tile_w, tile_y + tile_h);

    let Some(built) = build_gradient_paint(
        image,
        primary_tile,
        repeat,
        1.0,
        paint_scale,
        Some(cull_rect),
    ) else {
        return;
    };

    // 1. 先在图集物理空间压入 slot 硬矩形隔离裁剪，严防同页相邻槽位串绘。
    target.reset_transform();
    target.push_clip_rect(&slot_atlas_clip);
    target.set_transform(item_transform);

    // 2. 非 `no-clip` 时在元素局部空间压入对应圆角盒裁剪（叠角缩减时额外压入外边框盒防外凸）。
    let mut pushed_outer_clip = false;
    if let Some((clip_rect, clip_corners, clamped)) = box_clip {
        if clamped && !mask.corners.is_zero() {
            target.push_clip_path(&build_rounded_rect_path(border_rect, mask.corners));
            pushed_outer_clip = true;
        }
        if !clip_corners.is_zero() {
            target.push_clip_path(&build_rounded_rect_path(clip_rect, clip_corners));
        } else {
            target.push_clip_rect(&clip_rect);
        }
    }

    paint_tiled_image_layer(
        target,
        image,
        &built,
        1.0,
        origin_rect,
        primary_tile,
        repeat,
        cull_rect,
        paint_scale,
        item_transform,
        tile_budget,
    );

    if box_clip.is_some() {
        target.pop_clip();
    }
    if pushed_outer_clip {
        target.pop_clip();
    }
    target.pop_clip();
    target.reset_transform();
}

/// 在元素背景层之前、外阴影之后绘制经 WGSL Render-Graph 滤波完成的 `backdrop-filter` 槽位，
/// 并精确裁剪至元素本地圆角边框盒。
pub(super) fn paint_backdrop_slot(
    target: &mut impl PaintSink,
    rect: KurboRect,
    corners: super::CornerRadii,
    base_transform: Affine,
    item_transform: Affine,
    slot: &super::ResolvedFilterSlot,
) {
    if corners.is_zero() {
        target.push_clip_rect(&rect);
    } else {
        target.push_clip_path(&build_rounded_rect_path(rect, corners));
    }
    target.set_transform(base_transform * slot.composite_transform);
    target.reset_paint_transform();
    target.set_paint(PaintExternalImage {
        texture_id: slot.texture_id,
        region: PaintTextureRegion::Rect(slot.region),
        has_transparency: true,
        alpha: 1.0,
        quality: slot.quality,
    });
    target.fill_rect(&KurboRect::new(
        0.0,
        0.0,
        f64::from(slot.width),
        f64::from(slot.height),
    ));
    target.pop_clip();
    target.set_transform(item_transform);
}

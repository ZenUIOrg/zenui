//! 多层外阴影与 `inset` 内阴影绘制原语。
//!
//! 遵循 CSS Backgrounds & Borders Level 3 阴影绘制规则：
//! - 多层按声明逆序绘制（最后一层在最底，第一层在最顶）；
//! - 外阴影通过 `EvenOdd` 边框盒挖空，保证半透明背景不会被自身外阴影染色；
//! - 内阴影在背景之后、边框之前绘制，严格裁剪至内边距盒（padding box）；
//! - 等径正圆模糊阴影走 `vello_gpu` 单遍解析 `fill_blurred_rounded_rect_in`，
//!   非等径/逐角椭圆模糊阴影走单原语 `GaussianBlur` 滤镜层。

use vello_common::kurbo::{Affine, BezPath, Rect as KurboRect, Shape};
use vello_common::peniko::Fill;

use crate::scene::{PaintVisuals, ResolvedStyle};

use super::clip_stack::{ActiveClipStack, ExtraClip, RawClipKind};
use super::shape::{CornerRadii, append_path, build_rounded_rect_path, inset_rect};
use super::sink::{PaintFilter, PaintSink};
use super::{FilterBlurCtx, clamp_filter_blur_sigma, color};

struct ShadowSpec {
    offset_x: f64,
    offset_y: f64,
    blur: f32,
    spread: f64,
    rgba: [u8; 4],
    inset: bool,
}

fn collect_shadows(style: ResolvedStyle, visuals: Option<&PaintVisuals>) -> Vec<ShadowSpec> {
    if let Some(layers) = visuals.and_then(|v| v.box_shadows.as_deref()) {
        return layers
            .iter()
            .map(|l| ShadowSpec {
                offset_x: f64::from(l.offset_x.to_f32_px()),
                offset_y: f64::from(l.offset_y.to_f32_px()),
                blur: l.blur_radius.to_f32_px().max(0.0),
                spread: f64::from(l.spread_radius.to_f32_px()),
                rgba: l.color.0,
                inset: l.inset,
            })
            .collect();
    }
    let Some(shadow) = style.shadow() else {
        return Vec::new();
    };
    vec![ShadowSpec {
        offset_x: f64::from(shadow.offset_x()),
        offset_y: f64::from(shadow.offset_y()),
        blur: shadow.blur().max(0.0),
        spread: f64::from(shadow.spread()),
        rgba: shadow.color(),
        inset: false,
    }]
}

/// 绘制全部外阴影（背景之前）；逆序叠放并挖空元素自身边框盒。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_outer_shadows<S: PaintSink>(
    target: &mut S,
    rect: KurboRect,
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    blur_ctx: FilterBlurCtx,
    clip_stack: &ActiveClipStack,
    item_transform: Affine,
) {
    let shadows = collect_shadows(style, visuals);
    if !shadows.iter().any(|s| !s.inset) {
        return;
    }
    let border_path = build_rounded_rect_path(rect, corners);

    for shadow in shadows.iter().rev().filter(|s| !s.inset) {
        if shadow.offset_x == 0.0
            && shadow.offset_y == 0.0
            && shadow.spread == 0.0
            && shadow.blur == 0.0
        {
            continue;
        }
        let paint = shadow.rgba;
        if paint[3] == 0 {
            continue;
        }
        let shadow_rect = KurboRect::new(
            rect.x0 + shadow.offset_x - shadow.spread,
            rect.y0 + shadow.offset_y - shadow.spread,
            rect.x1 + shadow.offset_x + shadow.spread,
            rect.y1 + shadow.offset_y + shadow.spread,
        );
        if shadow_rect.width() <= 0.0 || shadow_rect.height() <= 0.0 {
            continue;
        }
        let shadow_corners = corners
            .adjust_for_shadow(shadow.spread)
            .clamp_overlap(shadow_rect.width(), shadow_rect.height());

        let build_cutout = |pad: f64| -> BezPath {
            let outer_bounds = KurboRect::new(
                shadow_rect.x0.min(rect.x0) - pad,
                shadow_rect.y0.min(rect.y0) - pad,
                shadow_rect.x1.max(rect.x1) + pad,
                shadow_rect.y1.max(rect.y1) + pad,
            );
            let mut cutout = outer_bounds.to_path(0.1);
            append_path(&mut cutout, &border_path);
            cutout
        };

        let draw_sharp_outer = |target: &mut S| {
            let cutout = build_cutout(4.0);
            target.set_fill_rule(Fill::EvenOdd);
            target.push_clip_path(&cutout);
            target.set_fill_rule(Fill::NonZero);
            if shadow_corners.is_zero() {
                target.fill_rect(&shadow_rect);
            } else {
                target.fill_path(&build_rounded_rect_path(shadow_rect, shadow_corners));
            }
            target.pop_clip();
        };

        target.set_paint(color(paint));
        if shadow.blur <= 0.0 {
            draw_sharp_outer(target);
        } else if let Some(r) = shadow_corners.uniform_circular() {
            let pad = (f64::from(shadow.blur) * 2.0).min(16_384.0) + 4.0;
            let cutout = build_cutout(pad);
            target.set_fill_rule(Fill::EvenOdd);
            target.fill_blurred_rounded_rect_in(
                &cutout,
                &shadow_rect,
                r as f32,
                shadow.blur / 2.0,
                false,
            );
            target.set_fill_rule(Fill::NonZero);
        } else {
            // 非等径或逐角圆角模糊阴影：经隔离滤镜层对完整未裁阴影盒高斯模糊，
            // 再由后置 `EvenOdd(cutout)` 严格挖空元素边框盒（同时尊重外层 `item.clip`）。
            let safe_sigma =
                clamp_filter_blur_sigma(blur_ctx, shadow.blur / 2.0, shadow_rect, false);
            if safe_sigma <= 0.0 {
                if !blur_ctx.is_degenerate() {
                    draw_sharp_outer(target);
                }
                continue;
            }
            let cutout = build_cutout(f64::from(safe_sigma) * 3.0 + 4.0);
            let shadow_path = build_rounded_rect_path(shadow_rect, shadow_corners);
            let filter = PaintFilter::GaussianBlur {
                std_deviation: safe_sigma,
            };
            let _ = clip_stack.with_filter_layer(
                target,
                item_transform,
                filter,
                Some(ExtraClip {
                    transform: item_transform,
                    path: &cutout,
                    fill_rule: Fill::EvenOdd,
                }),
                |scene| -> Result<(), ()> {
                    scene.set_paint(color(paint));
                    scene.fill_path(&shadow_path);
                    Ok(())
                },
            );
        }
    }
}

/// 绘制全部 `inset` 内阴影（背景之后、边框之前）；严格裁剪至内边距盒。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_inset_shadows<S: PaintSink>(
    target: &mut S,
    rect: KurboRect,
    border_widths: [f32; 4],
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    blur_ctx: FilterBlurCtx,
    clip_stack: &mut ActiveClipStack,
    item_transform: Affine,
) {
    let shadows = collect_shadows(style, visuals);
    if !shadows.iter().any(|s| s.inset) {
        return;
    }
    let pad_rect = inset_rect(
        rect,
        f64::from(border_widths[0]),
        f64::from(border_widths[1]),
        f64::from(border_widths[2]),
        f64::from(border_widths[3]),
    );
    if pad_rect.width() <= 0.0 || pad_rect.height() <= 0.0 {
        return;
    }
    let (pad_corners, pad_clamped) = corners.inset_clamped(
        f64::from(border_widths[0]),
        f64::from(border_widths[1]),
        f64::from(border_widths[2]),
        f64::from(border_widths[3]),
        pad_rect.width(),
        pad_rect.height(),
    );
    let pad_path = build_rounded_rect_path(pad_rect, pad_corners);
    let pushed_outer = pad_clamped && !corners.is_zero();
    if pushed_outer {
        clip_stack.push_ephemeral(
            target,
            item_transform,
            RawClipKind::Path(build_rounded_rect_path(rect, corners)),
            Fill::NonZero,
        );
        target.set_transform(item_transform);
    }

    for shadow in shadows.iter().rev().filter(|s| s.inset) {
        if shadow.offset_x == 0.0
            && shadow.offset_y == 0.0
            && shadow.spread == 0.0
            && shadow.blur == 0.0
        {
            continue;
        }
        let paint = shadow.rgba;
        if paint[3] == 0 {
            continue;
        }
        // 内阴影的“透空洞”由 padding box 按 offset 平移并按 spread 向内收缩形成。
        let hole_rect = KurboRect::new(
            pad_rect.x0 + shadow.offset_x + shadow.spread,
            pad_rect.y0 + shadow.offset_y + shadow.spread,
            pad_rect.x1 + shadow.offset_x - shadow.spread,
            pad_rect.y1 + shadow.offset_y - shadow.spread,
        );
        target.set_paint(color(paint));
        if hole_rect.width() <= 0.0 || hole_rect.height() <= 0.0 {
            // 洞宽/高归零：整个内边距盒被内阴影填满。
            target.fill_path(&pad_path);
            continue;
        }
        let hole_corners = pad_corners
            .adjust_for_shadow(-shadow.spread)
            .clamp_overlap(hole_rect.width(), hole_rect.height());

        let draw_sharp_inset = |target: &mut S| {
            let hole_path = build_rounded_rect_path(hole_rect, hole_corners);
            let mut ring = pad_rect.inflate(2.0, 2.0).to_path(0.1);
            append_path(&mut ring, &hole_path);
            target.push_clip_path(&pad_path);
            target.set_fill_rule(Fill::EvenOdd);
            target.fill_path(&ring);
            target.set_fill_rule(Fill::NonZero);
            target.pop_clip();
        };

        if shadow.blur <= 0.0 {
            draw_sharp_inset(target);
        } else if let Some(r) = hole_corners.uniform_circular() {
            target.fill_blurred_rounded_rect_in(
                &pad_path,
                &hole_rect,
                r as f32,
                shadow.blur / 2.0,
                true,
            );
        } else {
            let req_sigma = shadow.blur / 2.0;
            let reach_req = f64::from(req_sigma) * 3.0 + 2.0;
            if hole_rect.x1 <= pad_rect.x0 - reach_req
                || hole_rect.x0 >= pad_rect.x1 + reach_req
                || hole_rect.y1 <= pad_rect.y0 - reach_req
                || hole_rect.y0 >= pad_rect.y1 + reach_req
            {
                // 透空洞完全落在模糊半径之外：整个内边距盒呈实心内阴影色，无需滤镜层。
                target.fill_path(&pad_path);
                continue;
            }
            let base_shell = pad_rect.union(hole_rect);
            let safe_sigma = clamp_filter_blur_sigma(blur_ctx, req_sigma, base_shell, true);
            if safe_sigma <= 0.0 {
                if !blur_ctx.is_degenerate() {
                    if hole_rect.x1 <= pad_rect.x0
                        || hole_rect.x0 >= pad_rect.x1
                        || hole_rect.y1 <= pad_rect.y0
                        || hole_rect.y0 >= pad_rect.y1
                    {
                        target.fill_path(&pad_path);
                    } else {
                        draw_sharp_inset(target);
                    }
                }
                continue;
            }
            let reach_safe = f64::from(safe_sigma) * 3.0 + 2.0;
            if hole_rect.x1 <= pad_rect.x0 - reach_safe
                || hole_rect.x0 >= pad_rect.x1 + reach_safe
                || hole_rect.y1 <= pad_rect.y0 - reach_safe
                || hole_rect.y0 >= pad_rect.y1 + reach_safe
            {
                target.fill_path(&pad_path);
                continue;
            }
            let pad = f64::from(safe_sigma) * 3.0 + 4.0;
            let outer_shell = KurboRect::new(
                base_shell.x0 - pad,
                base_shell.y0 - pad,
                base_shell.x1 + pad,
                base_shell.y1 + pad,
            );
            let mut ring: BezPath = outer_shell.to_path(0.1);
            append_path(&mut ring, &build_rounded_rect_path(hole_rect, hole_corners));
            let filter = PaintFilter::GaussianBlur {
                std_deviation: safe_sigma,
            };
            let _ = clip_stack.with_filter_layer(
                target,
                item_transform,
                filter,
                Some(ExtraClip {
                    transform: item_transform,
                    path: &pad_path,
                    fill_rule: Fill::NonZero,
                }),
                |scene| -> Result<(), ()> {
                    scene.set_paint(color(paint));
                    scene.set_fill_rule(Fill::EvenOdd);
                    scene.fill_path(&ring);
                    scene.set_fill_rule(Fill::NonZero);
                    Ok(())
                },
            );
        }
    }
    if pushed_outer {
        clip_stack.pop_ephemeral(target);
    }
}

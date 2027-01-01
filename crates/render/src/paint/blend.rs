//! 混合模式映射、滤镜槽位/模糊预算与背景盒几何辅助（供 `paint`、`gradient`、`gpu` 共享）。

#[cfg(feature = "gpu")]
use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, Rect as KurboRect};
#[cfg(feature = "gpu")]
use vello_common::peniko::ImageQuality;
#[cfg(feature = "gradients")]
use vello_common::peniko::color::{AlphaColor, Srgb};
use vello_common::peniko::{BlendMode, Compose, Mix};
#[cfg(feature = "gpu")]
use zenui_gpu::TextureViewId;
use zenui_style::cascade::{BackgroundBoxVal, BlendModeVal};
#[cfg(feature = "gradients")]
use zenui_style::cascade::{BackgroundSizeLayer, LengthPercentageOrAuto};

use super::shape::{CornerRadii, build_rounded_rect_path, inset_rect};
use super::{PaintSink, color};

/// 将样式引擎计算的 [`BlendModeVal`] 映射为 `vello_gpu` 混合模式。
///
/// - `Normal` 返回 `None`（默认 `SrcOver` 快速路径，无需混合图层）；
/// - 16 种标准 W3C `<blend-mode>` 映射至对应的 `Mix::*` + `Compose::SrcOver`；
/// - `PlusLighter` 映射至 `Mix::Normal` + `Compose::PlusLighter`（对齐 W3C Compositing 2）；
/// - `PlusDarker` 已在 `CapabilityMatrix::CURRENT` 解析期拒绝，若经 `FULL_CASCADE` 到达渲染期则返回 `None`。
#[must_use]
pub(crate) const fn blend_mode_to_vello(mode: BlendModeVal) -> Option<BlendMode> {
    let mix = match mode {
        BlendModeVal::Normal | BlendModeVal::PlusDarker => return None,
        BlendModeVal::PlusLighter => {
            return Some(BlendMode::new(Mix::Normal, Compose::PlusLighter));
        }
        BlendModeVal::Multiply => Mix::Multiply,
        BlendModeVal::Screen => Mix::Screen,
        BlendModeVal::Overlay => Mix::Overlay,
        BlendModeVal::Darken => Mix::Darken,
        BlendModeVal::Lighten => Mix::Lighten,
        BlendModeVal::ColorDodge => Mix::ColorDodge,
        BlendModeVal::ColorBurn => Mix::ColorBurn,
        BlendModeVal::HardLight => Mix::HardLight,
        BlendModeVal::SoftLight => Mix::SoftLight,
        BlendModeVal::Difference => Mix::Difference,
        BlendModeVal::Exclusion => Mix::Exclusion,
        BlendModeVal::Hue => Mix::Hue,
        BlendModeVal::Saturation => Mix::Saturation,
        BlendModeVal::Color => Mix::Color,
        BlendModeVal::Luminosity => Mix::Luminosity,
    };
    Some(BlendMode::new(mix, Compose::SrcOver))
}

/// 供高斯模糊阴影滤镜层共享的设备空间中间纹理预算上下文。
///
/// `vello_gpu` 按每轴中间纹理预算分配滤镜层纹理（默认上限 `max(4096, scene_dim + 512)` 并受设备
/// `max_texture_dimension_2d` 约束），并在两端各预留 `3σ` 滤波外扩、tile 对齐与 `FILTER_ATLAS_PADDING = 6`；
/// 在提交滤镜前统一夹紧 `std_deviation` 可防止超大合法 CSS `blur` 触发 `IntermediateTextureError::TooLarge`
/// 或过度膨胀常驻显存。
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "shadows"), allow(dead_code))]
pub(super) struct FilterBlurCtx {
    pub(super) max_filter_w: u32,
    pub(super) max_filter_h: u32,
    pub(super) scene_w: u32,
    pub(super) scene_h: u32,
    pub(super) transform_coeffs: [f32; 4],
    pub(super) window_scale: f32,
}

/// 已由 WGSL Render-Graph 完成离屏滤波的 `EffectSpan` 产物槽位，供父场景直接贴回。
#[cfg(feature = "gpu")]
pub(crate) struct ResolvedFilterSlot {
    pub(crate) texture_id: u64,
    pub(crate) view_id: TextureViewId,
    pub(crate) atlas_size: (u32, u32),
    pub(crate) region: RectU16,
    pub(crate) composite_transform: Affine,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) quality: ImageQuality,
}

impl FilterBlurCtx {
    pub(super) fn from_physical_affine(
        phys: Affine,
        scene_w: u32,
        scene_h: u32,
        max_filter_dims: (u32, u32),
    ) -> Self {
        let [a, b, c, d, _, _] = phys.as_coeffs();
        Self {
            max_filter_w: max_filter_dims.0,
            max_filter_h: max_filter_dims.1,
            scene_w,
            scene_h,
            transform_coeffs: [a as f32, b as f32, c as f32, d as f32],
            window_scale: 1.0,
        }
    }

    /// 变换矩阵双轴缩放均为零或非有限时返回 `true`（此时源几何本身已退化为零面积，不应绘制）。
    #[cfg(feature = "shadows")]
    pub(super) fn is_degenerate(self) -> bool {
        let [a, b, c, d] = self.transform_coeffs;
        let sx = (a.abs() + c.abs()) * self.window_scale;
        let sy = (b.abs() + d.abs()) * self.window_scale;
        (!sx.is_finite() || sx <= 1e-6) && (!sy.is_finite() || sy <= 1e-6)
    }
}

/// 将请求的高斯标准差夹紧到当前每轴中间纹理尺寸预算内；若源几何或变换退化/无剩余滤镜预算则返回 `0.0`。
#[cfg(feature = "shadows")]
pub(super) fn clamp_filter_blur_sigma(
    ctx: FilterBlurCtx,
    requested_sigma: f32,
    src_local_rect: KurboRect,
    grows_with_blur: bool,
) -> f32 {
    if !requested_sigma.is_finite() || requested_sigma <= 0.0 {
        return 0.0;
    }
    let [a, b, c, d] = ctx.transform_coeffs;
    let w = src_local_rect.width().max(0.0) as f32;
    let h = src_local_rect.height().max(0.0) as f32;
    let src_dev_w = (w * a.abs() + h * c.abs()) * ctx.window_scale;
    let src_dev_h = (w * b.abs() + h * d.abs()) * ctx.window_scale;
    let scale_x = (a.abs() + c.abs()) * ctx.window_scale;
    let scale_y = (b.abs() + d.abs()) * ctx.window_scale;
    if (!scale_x.is_finite() || scale_x <= 1e-6) && (!scale_y.is_finite() || scale_y <= 1e-6) {
        return 0.0;
    }

    const EXACT_OVERHEAD_PX: f32 = 28.0;
    let axis_limit = |src_dev: f32, scene_dim: u32, max_dim: u32, axis_scale: f32| -> f32 {
        if !axis_scale.is_finite() || axis_scale <= 1e-6 {
            return f32::INFINITY;
        }
        let max_f = max_dim as f32;
        let scene_snapped = scene_dim.next_multiple_of(4) as f32;
        let by_scene = ((max_f - scene_snapped - EXACT_OVERHEAD_PX) / (12.0 * axis_scale)).max(0.0);
        let by_src = if !src_dev.is_finite() {
            0.0
        } else if grows_with_blur {
            ((max_f - src_dev - 8.0 * axis_scale - EXACT_OVERHEAD_PX) / (12.0 * axis_scale))
                .max(0.0)
        } else {
            ((max_f - src_dev - EXACT_OVERHEAD_PX) / (6.0 * axis_scale)).max(0.0)
        };
        by_src.max(by_scene)
    };

    let max_x = axis_limit(src_dev_w, ctx.scene_w, ctx.max_filter_w, scale_x);
    let max_y = axis_limit(src_dev_h, ctx.scene_h, ctx.max_filter_h, scale_y);
    requested_sigma.min(max_x).min(max_y).max(0.0)
}

/// 解析 `background-clip` / `background-origin` 对应的几何盒与圆角半径，并指示内缩叠角是否触发裁剪。
pub(crate) fn resolve_bg_box_checked(
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    box_kind: BackgroundBoxVal,
) -> (KurboRect, CornerRadii, bool) {
    match box_kind {
        BackgroundBoxVal::BorderBox
        | BackgroundBoxVal::Text
        | BackgroundBoxVal::BorderArea
        | BackgroundBoxVal::BorderAreaText => (border_rect, corners, false),
        BackgroundBoxVal::PaddingBox => {
            // CSS Overflow 3：滚动条槽位位于内边框边与外内边距边之间，空闲或透明槽位的背景按
            // padding 的延伸绘制，因此背景定位/裁剪的 `padding-box` 仍停留在内边框边，不扣除槽位宽度
            // （滚动内容裁剪由 `overflow_clip_shape` / `self_overflow_clip_kind` 另行扣除槽位）。
            let r = inset_rect(
                border_rect,
                f64::from(border_widths[0]),
                f64::from(border_widths[1]),
                f64::from(border_widths[2]),
                f64::from(border_widths[3]),
            );
            let (c, clamped) = corners.inset_clamped(
                f64::from(border_widths[0]),
                f64::from(border_widths[1]),
                f64::from(border_widths[2]),
                f64::from(border_widths[3]),
                r.width(),
                r.height(),
            );
            (r, c, clamped)
        }
        BackgroundBoxVal::ContentBox => {
            let top = f64::from(border_widths[0]) + f64::from(padding_widths[0]);
            let right = f64::from(border_widths[1]) + f64::from(padding_widths[1]);
            let bottom = f64::from(border_widths[2]) + f64::from(padding_widths[2]);
            let left = f64::from(border_widths[3]) + f64::from(padding_widths[3]);
            let r = inset_rect(border_rect, top, right, bottom, left);
            let (c, clamped) =
                corners.inset_clamped(top, right, bottom, left, r.width(), r.height());
            (r, c, clamped)
        }
    }
}

pub(crate) fn resolve_bg_box(
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    box_kind: BackgroundBoxVal,
) -> (KurboRect, CornerRadii) {
    let (r, c, _) = resolve_bg_box_checked(
        border_rect,
        border_widths,
        padding_widths,
        corners,
        box_kind,
    );
    (r, c)
}

/// 填充单色背景盒；若内盒圆角因叠角缩减可能凸出外边框盒，自动补压外边框盒裁剪守住 `inner ⊆ outer`。
pub(super) fn fill_bg_box_checked(
    target: &mut impl PaintSink,
    border_rect: KurboRect,
    border_corners: CornerRadii,
    clip_rect: KurboRect,
    clip_corners: CornerRadii,
    clamped: bool,
    rgba: [u8; 4],
) {
    let pushed = push_bg_box_clip(
        target,
        border_rect,
        border_corners,
        clip_rect,
        clip_corners,
        clamped,
        false,
    );
    target.set_paint(color(rgba));
    if clip_corners.is_zero() {
        target.fill_rect(&clip_rect);
    } else {
        target.fill_path(&build_rounded_rect_path(clip_rect, clip_corners));
    }
    for _ in 0..pushed {
        target.pop_clip();
    }
}

/// 压入背景盒裁剪（`include_inner = true` 时压入内盒裁剪，`clamped` 时额外前置外边框盒裁剪）；返回压入层数。
pub(super) fn push_bg_box_clip(
    target: &mut impl PaintSink,
    border_rect: KurboRect,
    border_corners: CornerRadii,
    clip_rect: KurboRect,
    clip_corners: CornerRadii,
    clamped: bool,
    include_inner: bool,
) -> usize {
    let mut n = 0usize;
    if clamped && !border_corners.is_zero() {
        target.push_clip_path(&build_rounded_rect_path(border_rect, border_corners));
        n += 1;
    }
    if include_inner {
        if !clip_corners.is_zero() {
            target.push_clip_path(&build_rounded_rect_path(clip_rect, clip_corners));
        } else {
            target.push_clip_rect(&clip_rect);
        }
        n += 1;
    }
    n
}

#[cfg(feature = "gradients")]
pub(super) fn scale_alpha(c: AlphaColor<Srgb>, factor: f32) -> AlphaColor<Srgb> {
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

#[cfg(feature = "gradients")]
pub(super) fn resolve_tile_size(origin: KurboRect, size: BackgroundSizeLayer) -> (f64, f64) {
    let w = origin.width();
    let h = origin.height();
    match size {
        BackgroundSizeLayer::Cover | BackgroundSizeLayer::Contain => (w, h),
        BackgroundSizeLayer::Explicit(sx, sy) => {
            let rw = match sx {
                LengthPercentageOrAuto::Auto => w,
                LengthPercentageOrAuto::Value(lp) => lp.resolve_px_f64(w).max(0.0),
            };
            let rh = match sy {
                LengthPercentageOrAuto::Auto => h,
                LengthPercentageOrAuto::Value(lp) => lp.resolve_px_f64(h).max(0.0),
            };
            (rw, rh)
        }
    }
}

//! 场景绘制记录、几何原语与后端无关 [`PaintSink`] 编码入口。
//!
//! 编码始终产出完整帧：记录保存未平移内容坐标，这里按每条记录的平移与
//! 有效裁剪编码一次（ADR-0010 / ADR-0048）。记录重建与 damage 的产出在
//! [`records`]；滚动条几何同时供宿主命中测试使用；纯 CPU 局部编码/离屏滤镜规划位于
//! [`partial`] 与 [`filter_plan`]；启用 `gpu` 特性后进一步编入圆角边框、阴影、渐变与
//! [`PaintSink`] 编码器实现。

#[cfg(feature = "gpu")]
mod blend;
#[cfg(feature = "gpu")]
mod border;
#[cfg(feature = "gpu")]
mod clip_stack;
#[cfg(feature = "gpu")]
mod encode;
#[cfg(feature = "effects")]
pub(crate) mod filter_plan;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient_avg;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient_bands;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient_build;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient_overlay;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient_project;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient_radial;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient_stops;
#[cfg(all(feature = "gpu", feature = "gradients"))]
mod gradient_subdiv;
#[cfg(all(feature = "effects", feature = "gpu"))]
mod mask;
mod partial;
mod records;
#[cfg(feature = "gpu")]
mod scale;
mod scrollbar;
#[cfg(all(feature = "gpu", feature = "shadows"))]
mod shadow;
mod shape;
#[cfg(feature = "gpu")]
mod sink;
pub(crate) mod superellipse;
#[cfg(feature = "gpu")]
mod text_effects;

/// 单帧全部背景/蒙版图层累计允许展开的最大平铺瓦片预算，防止恶意超大盒或极细周期触发 CPU/GPU DoS。
#[cfg(feature = "gpu")]
pub(crate) const MAX_FRAME_BG_TILES: usize = 65_536;

#[cfg(all(feature = "gpu", feature = "shadows"))]
use self::blend::{FilterBlurCtx, clamp_filter_blur_sigma};
#[cfg(feature = "gpu")]
pub(crate) use self::blend::{ResolvedFilterSlot, resolve_bg_box, resolve_bg_box_checked};
#[cfg(feature = "gpu")]
pub(crate) use self::border::outline_outer_corners;
#[cfg(all(feature = "effects", feature = "gpu"))]
pub(crate) use self::encode::encode_filtered_span_offscreen;
#[cfg(all(feature = "gpu", feature = "shadows"))]
use self::encode::glyphs_offset;
#[cfg(all(feature = "gpu", any(feature = "gradients", feature = "effects")))]
use self::encode::inverse_map_rect_affine;
#[cfg(all(feature = "gpu", feature = "gradients"))]
use self::encode::push_self_overflow_clip;
#[cfg(all(feature = "gpu", feature = "effects"))]
use self::encode::world_physical_transform;
#[cfg(feature = "gpu")]
pub(crate) use self::encode::{
    EncodeStats, INACTIVE_WINDOW_SELECTION_BG, encode, snap_axis_aligned_caret,
};
#[cfg(feature = "gpu")]
use self::encode::{color, encode_item, encode_span, fill, logical_rect, with_opacity};
#[cfg(all(feature = "effects", feature = "gpu"))]
pub(crate) use self::mask::encode_mask_layer_offscreen;
#[cfg(all(feature = "effects", feature = "gpu"))]
pub(crate) use self::partial::encode_span_range;
pub use self::partial::planned_encode_ops;
#[cfg(feature = "gpu")]
pub use self::partial::planned_encode_ops_for_target;
#[cfg(feature = "gpu")]
pub(crate) use self::partial::{
    PartialEncodePlan, encode_partial, plan_partial_encode, plan_partial_encode_for_phys_rects,
};
#[cfg(any(feature = "gpu", feature = "effects"))]
pub(crate) use self::records::PaintFrame;
pub use self::records::{PaintCache, PaintStats};
#[cfg(feature = "gpu")]
use self::scale::PaintScale;
pub(crate) use self::scrollbar::INSET as SCROLLBAR_INSET;
#[cfg(feature = "gpu")]
pub(crate) use self::scrollbar::RADIUS as SCROLLBAR_RADIUS;
pub use self::scrollbar::Scrollbar;
#[cfg(feature = "effects")]
pub(crate) use self::shape::build_rounded_rect_path;
pub(crate) use self::shape::{CornerRadii, effective_border_widths};
#[cfg(feature = "gpu")]
pub(crate) use self::sink::{
    GlyphDrawError, PaintBrush, PaintFilter, PaintGlyphRun, PaintSink, PaintTextureRegion,
    font_embolden_logical_amount,
};
#[cfg(feature = "gpu")]
pub(crate) use self::text_effects::disjoint_rect_union;

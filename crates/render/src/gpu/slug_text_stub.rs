//! `slug-text` 未启用时的轻量占位模块（`#![forbid(unsafe_code)]`）。
//!
//! 轴对齐文本全量走 [`super::sdf_atlas::SdfMaskAtlas`]（`MaskR8`/`LcdRgba8`），
//! 旋转/斜切文本无缝回退至 Tier-1 `SparseStrips`，零 `slug_text` 着色器与曲线分带缓存开销。

use zenui_gpu::{
    BindGroupId, BindSlotLayoutId, BindingSlotKind, RenderDevice, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry,
};

use crate::scene::{PaintElement, PaintVisuals, PositionedGlyph, ResolvedStyle, TextRun};

use super::PlatformDevice;
use super::RenderPalette;
use super::clip_chain::{ClipChainArena, ClipChainNode};
use super::sdf_foreground::ForegroundPrim;

pub(super) const SLUG_PPEM_THRESHOLD: f32 = f32::INFINITY;
pub(super) const SLUG_VARIABLE_FONT_MIN_PPEM: f32 = f32::INFINITY;
pub(super) const SLUG_STRIDE: u64 = 112;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct SlugGlyphInstance {
    pub(super) origin_axis_x: [f32; 4],
    pub(super) axis_y_pad: [f32; 4],
    pub(super) em_bounds: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) color: [f32; 4],
    pub(super) band_xform: [f32; 4],
    pub(super) band_meta: [u32; 4],
}

pub(super) fn pack_slug_instance(out: &mut Vec<u8>, inst: SlugGlyphInstance) {
    for arr in [
        inst.origin_axis_x,
        inst.axis_y_pad,
        inst.em_bounds,
        inst.clip_rect,
        inst.color,
        inst.band_xform,
    ] {
        for f in arr {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    for u in inst.band_meta {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

pub(super) fn create_slug_bind_group_layout(device: &impl RenderDevice) -> BindSlotLayoutId {
    device
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("zenui slug text stub bgl"),
            entries: &[StaticBindSlotEntry {
                binding: 0,
                visibility: ShaderStageFlags::FRAGMENT,
                kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
            }],
        })
        .expect("slug stub bgl")
}

pub(super) struct SlugGlyphCache;

impl SlugGlyphCache {
    pub(super) const fn new() -> Self {
        Self
    }

    pub(super) fn clear_gpu_for_layout_change(&mut self) {}

    pub(super) fn begin_frame(&mut self) {}

    pub(super) const fn generation(&self) -> u64 {
        0
    }

    pub(super) const fn stats(&self) -> (usize, usize, u64) {
        (0, 0, 0)
    }

    pub(super) const fn bind_group(&self) -> Option<BindGroupId> {
        None
    }

    pub(super) fn flush_to_gpu(&mut self, _device: &PlatformDevice, _slug_bgl: BindSlotLayoutId) {}
}

#[allow(dead_code)]
pub(super) enum AxisSlugEmit {
    Handled,
    NoOutline,
    BudgetThrottled,
    FallbackElement,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn try_emit_axis_aligned_slug_glyph(
    _run: &TextRun,
    _glyph: PositionedGlyph,
    _world_phys: [f32; 6],
    _skew_tan: f32,
    _embolden_em: f32,
    _coords: &[i16],
    _text_clip_phys: [f32; 4],
    _ancestor_clips: &[ClipChainNode],
    _clip_dedup_floor: usize,
    _clip_arena: &mut ClipChainArena,
    _color_f32: [f32; 4],
    _slug_cache: &mut SlugGlyphCache,
    _slugs: &mut Vec<SlugGlyphInstance>,
    _prims: &mut Vec<ForegroundPrim>,
    _text_stage_bounds: &mut [f32; 4],
    _overall: &mut [f32; 4],
) -> AxisSlugEmit {
    AxisSlugEmit::BudgetThrottled
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_rotated_slug_text(
    _element: &PaintElement,
    _style: ResolvedStyle,
    _visuals: Option<&PaintVisuals>,
    _world_phys: [f32; 6],
    _target_is_linear_fp16: bool,
    _clip_phys: [f32; 4],
    _ancestor_clips: &[ClipChainNode],
    _clip_dedup_floor: usize,
    _clip_arena: &mut ClipChainArena,
    _palette: RenderPalette,
    _slug_cache: &mut SlugGlyphCache,
    _slugs: &mut Vec<SlugGlyphInstance>,
    _prims: &mut Vec<ForegroundPrim>,
) -> Option<[f32; 4]> {
    None
}

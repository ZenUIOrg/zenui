//! Tier-1 内联 `SparseStrips` 矢量引擎与完整画刷表（`#![forbid(unsafe_code)]`）。
//!
//! 实现 ADR-0096 规定的 24 字节紧凑 [`GpuStrip`] 实例布局与只读存储缓冲绑定：
//! - 复用 `#![forbid(unsafe_code)]` 的 `vello_common::StripGenerator` 生成解析抗锯齿稀疏带与实心内段，
//!   并在 CPU 侧纵向合批连续同宽实心带压低实例数；
//! - `alphas`、`paint_table` 与 `clip_slots` 均经只读存储缓冲绑定（WGSL 零 `arrayLength()` 调用）；
//! - 完整画刷表覆盖：内联 RGBA8 纯色、FP32/HDR 纯色、1D FP16 LUT 多色标 sRGB/Oklab/Oklch
//!   线性/径向（含 4 种 Focal/Strip 分支）/锥形渐变（`Pad`/`Repeat`/`Reflect`）、解析圆角模糊盒与图像画刷；
//! - 与 Tier-0 SDF 共享同一 `@group(0)` 视口与 `R8Unorm` 裁剪掩码 ABI，可直接内联录制进同一有序 `RenderPass`。

use std::collections::HashMap;
use std::ops::Range;

use vello_common::blurred_rounded_rect::BlurredRoundedRectangle;
use vello_common::color::cache_key::CacheKey;
use vello_common::color::{AlphaColor, Srgb};
use vello_common::encode::{
    EncodeExt, EncodedGradient, EncodedKind, EncodedPaint, FocalKind, GradientCacheKey, RadialKind,
};
use vello_common::fearless_simd::{Level, dispatch};
use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, Rect as KurboRect};
use vello_common::paint::Paint;
use vello_common::peniko::{Extend, Gradient};
use vello_common::strip::{StripAlphaFillSegment, StripFillSegment, visit_strip_fill_segments};
use vello_common::strip_generator::StripStorage;
use vello_common::tile::Tile;
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferId, BufferUsages, ColorTargetState,
    ColorWrites, CommandRecorder, Extent3d, ExternalAlphaMode, Origin3d, PrimitiveTopology,
    RenderDevice, RenderPipelineDescriptor, RenderPipelineId, ShaderModuleDescriptor,
    ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor, StaticBindSlotEntry,
    TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureFormat, TextureId,
    TextureUsages, TextureViewDescriptor, TextureViewId, VertexBufferLayout, VertexStepMode,
};

use super::PlatformDevice;
use super::aot_shaders;
use super::clip_mask::{ClipMaskSlot, GPU_STRIP_ATTRS, GPU_STRIP_STRIDE};
use super::half_float::f32_to_f16_bits;
use super::sdf_image::external_uv_and_clamp;
use crate::paint::PaintTextureRegion;

/// `GpuStrip` 精确实例字节步幅（24 字节，与 ADR-0096 契约严格锁定）。
pub(crate) const STRIP_INSTANCE_STRIDE: usize = 24;
const _: () = assert!(GPU_STRIP_STRIDE as usize == STRIP_INSTANCE_STRIDE);

/// 表示全实心 1.0 覆盖率条带的 `alpha_offset` 哨兵值（零存储缓冲读取）。
pub(crate) const ALPHA_OFFSET_DENSE: u32 = u32::MAX;
/// `clip_slot_and_flags` 高 16 位标志：实心条带，无需读取 `ss_alphas`。
pub(crate) const STRIP_FLAG_DENSE: u16 = 1 << 0;

/// 1D FP16 梯度 LUT 纹理最大行宽（2 的幂，便于位运算折叠 2D 坐标）。
const MAX_GRAD_LUT_TEX_WIDTH: u32 = 4096;

/// 画刷种类（占 `GpuStrip::paint_idx_and_kind` 高 4 位）。
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "shadows"), allow(dead_code))]
pub(crate) enum StripPaintKind {
    SolidInline = 0,
    SolidF32 = 1,
    LinearGradient = 2,
    RadialGradient = 3,
    SweepGradient = 4,
    BlurredRoundedRect = 5,
    ImageBrush = 6,
}

/// 24 字节紧凑 GPU 稀疏条带实例（显式小端打包，零 `unsafe`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GpuStrip {
    pub(crate) x: u16,
    pub(crate) y: u16,
    pub(crate) w: u16,
    pub(crate) h: u16,
    pub(crate) alpha_offset: u32,
    pub(crate) paint_idx_and_kind: u32,
    pub(crate) clip_slot_and_flags: u32,
    pub(crate) layer_meta: u32,
}

impl GpuStrip {
    #[inline]
    pub(crate) const fn pack_paint_idx_and_kind(kind: StripPaintKind, paint_idx: u32) -> u32 {
        ((kind as u32) << 28) | (paint_idx & 0x0fff_ffff)
    }

    #[inline]
    pub(crate) const fn pack_clip_slot_and_flags(clip_slot: u16, flags: u16) -> u32 {
        ((flags as u32) << 16) | (clip_slot as u32)
    }

    #[inline]
    pub(crate) fn write_le_bytes(self, out: &mut Vec<u8>) {
        let xy = u32::from(self.x) | (u32::from(self.y) << 16);
        let wh = u32::from(self.w) | (u32::from(self.h) << 16);
        for word in [
            xy,
            wh,
            self.alpha_offset,
            self.paint_idx_and_kind,
            self.clip_slot_and_flags,
            self.layer_meta,
        ] {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
}

/// 打包直通 RGBA8 颜色为小端 `u32`（与 WGSL `unpack4x8unorm` 严格一致）。
#[inline]
pub(crate) const fn pack_rgba8_u32(rgba: [u8; 4]) -> u32 {
    (rgba[0] as u32) | ((rgba[1] as u32) << 8) | ((rgba[2] as u32) << 16) | ((rgba[3] as u32) << 24)
}

/// 将 `f32` 直通色量化为 `[u8; 4]`（支持 `[0, 1]` 范围快速内联；超 `[0, 1]` HDR/宽色域自动走 `SolidF32`）。
#[inline]
fn try_inline_rgba8(color: AlphaColor<Srgb>) -> Option<u32> {
    let c = color.components;
    if c.iter().all(|&v| v.is_finite() && (0.0..=1.0).contains(&v)) {
        let q = |v: f32| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        // 仅当量化回 f32 误差极小时走内联；或全部标准 8-bit 颜色均可精确无损还原。
        let bytes = [q(c[0]), q(c[1]), q(c[2]), q(c[3])];
        let exact = bytes
            .iter()
            .zip(c.iter())
            .all(|(&b, &orig)| ((f32::from(b) / 255.0) - orig).abs() <= 1e-4);
        if exact {
            return Some(pack_rgba8_u32(bytes));
        }
    }
    None
}

/// 已编码至 [`SparseStripBatch`] 的画刷引用（供后续发射条带实例复用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EncodedStripPaint {
    pub(crate) paint_idx_and_kind: u32,
    pub(crate) layer_meta: u32,
    pub(crate) image_texture_id: Option<u64>,
}

const SS_GRAD_FLAG_CONSTANT: u32 = 1 << 21;

#[derive(Clone, Copy)]
enum CachedGradLut {
    Constant {
        color: [f32; 4],
        lut_start: Option<u32>,
    },
    Varying {
        start: u32,
        width: u32,
    },
}

/// 帧内 `SparseStrips` CPU 暂存批次（支持零拷贝多遍上传至 GPU 只读存储缓冲与 1D FP16 梯度 LUT）。
pub(crate) struct SparseStripBatch {
    simd_level: Level,
    strip_bytes: Vec<u8>,
    strip_count: u32,
    alphas_u32: Vec<u32>,
    paint_words: Vec<[u32; 4]>,
    grad_lut_f16: Vec<u16>,
    grad_lut_cache: HashMap<CacheKey<GradientCacheKey>, CachedGradLut>,
    clip_slot_words: Vec<[f32; 4]>,
    tmp_encoded_paints: Vec<EncodedPaint>,
    dither_offset: [f32; 2],
    /// 纵向合批缓冲：当前活跃行中可向下延伸的实心条带 `(x0, w, y_end, strip_index)`。
    dense_runs_prev: Vec<(u16, u16, u16, u32)>,
    dense_runs_curr: Vec<(u16, u16, u16, u32)>,
}

impl Default for SparseStripBatch {
    fn default() -> Self {
        Self::new()
    }
}

impl SparseStripBatch {
    pub(crate) fn new() -> Self {
        Self {
            simd_level: Level::new(),
            strip_bytes: Vec::with_capacity(4096),
            strip_count: 0,
            alphas_u32: Vec::with_capacity(4096),
            paint_words: Vec::with_capacity(128),
            grad_lut_f16: Vec::with_capacity(1024 * 4),
            grad_lut_cache: HashMap::new(),
            clip_slot_words: Vec::with_capacity(32),
            tmp_encoded_paints: Vec::with_capacity(4),
            dither_offset: [0.0, 0.0],
            dense_runs_prev: Vec::with_capacity(16),
            dense_runs_curr: Vec::with_capacity(16),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.strip_bytes.clear();
        self.strip_count = 0;
        self.alphas_u32.clear();
        self.paint_words.clear();
        self.grad_lut_f16.clear();
        self.grad_lut_cache.clear();
        self.clip_slot_words.clear();
        self.tmp_encoded_paints.clear();
        self.dither_offset = [0.0, 0.0];
        self.dense_runs_prev.clear();
        self.dense_runs_curr.clear();
    }

    /// 设置离屏槽位/模糊层还原场景空间像素坐标所需的 TPDF 抖动偏移 `[scene_x - target_x, scene_y - target_y]`。
    #[inline]
    pub(crate) fn set_dither_offset(&mut self, offset: [f32; 2]) {
        self.dither_offset = offset;
    }

    #[inline]
    pub(crate) const fn strip_count(&self) -> u32 {
        self.strip_count
    }

    #[inline]
    pub(crate) const fn is_empty(&self) -> bool {
        self.strip_count == 0
    }

    /// 登记全部已分配的 [`ClipMaskSlot`]，使其 1-based `slot_id` 与 `ss_clip_slots` 存储缓冲下标精确对齐。
    pub(crate) fn set_clip_slots(&mut self, slots: &[ClipMaskSlot]) {
        self.clip_slot_words.clear();
        self.clip_slot_words.reserve(slots.len() * 2);
        for (idx, slot) in slots.iter().enumerate() {
            debug_assert_eq!(usize::from(slot.slot_id), idx + 1);
            let words = slot.pack_storage_words();
            self.clip_slot_words.push(words[0]);
            self.clip_slot_words.push(words[1]);
        }
    }

    /// 编码纯色画刷：常规 `[0, 1]` 8-bit 颜色走零查表内联，宽色域/高精度颜色走 `SolidF32`（支持 FP16 `> 1.0`）。
    pub(crate) fn encode_solid(&mut self, color: AlphaColor<Srgb>) -> EncodedStripPaint {
        if let Some(packed) = try_inline_rgba8(color) {
            return EncodedStripPaint {
                paint_idx_and_kind: GpuStrip::pack_paint_idx_and_kind(
                    StripPaintKind::SolidInline,
                    0,
                ),
                layer_meta: packed,
                image_texture_id: None,
            };
        }
        let c = color.components;
        let a = c[3];
        self.encode_solid_f32_premul([c[0] * a, c[1] * a, c[2] * a, a])
    }

    /// 直接编码高精度预乘 RGBA `f32`（支持 `Rgba16Float` 扩展线性/HDR 颜色 `> 1.0`）。
    pub(crate) fn encode_solid_f32_premul(&mut self, rgba_pm: [f32; 4]) -> EncodedStripPaint {
        let idx = self.paint_words.len() as u32;
        self.paint_words.push([
            rgba_pm[0].to_bits(),
            rgba_pm[1].to_bits(),
            rgba_pm[2].to_bits(),
            rgba_pm[3].to_bits(),
        ]);
        EncodedStripPaint {
            paint_idx_and_kind: GpuStrip::pack_paint_idx_and_kind(StripPaintKind::SolidF32, idx),
            layer_meta: 0,
            image_texture_id: None,
        }
    }

    /// 编码任意 CSS 多色标渐变（线性/径向/锥形、sRGB/Oklab/Oklch/HSL、`Pad`/`Repeat`/`Reflect`）与 1D FP16 LUT。
    pub(crate) fn encode_gradient(
        &mut self,
        gradient: &Gradient,
        effective_paint_transform: Affine,
    ) -> Option<EncodedStripPaint> {
        self.tmp_encoded_paints.clear();
        let paint = gradient.encode_into(
            &mut self.tmp_encoded_paints,
            effective_paint_transform,
            None,
        )?;
        match paint {
            Paint::Solid(premul) => {
                let c = premul.as_premul_f32().components;
                Some(self.encode_solid_f32_premul(c))
            }
            Paint::Indexed(idx) => {
                let tmp = std::mem::take(&mut self.tmp_encoded_paints);
                let result = match &tmp[idx.index()] {
                    EncodedPaint::Gradient(enc) => Some(self.push_encoded_gradient(enc)),
                    _ => None,
                };
                self.tmp_encoded_paints = tmp;
                result
            }
        }
    }

    fn push_encoded_gradient(&mut self, enc: &EncodedGradient) -> EncodedStripPaint {
        let cached = if let Some(&entry) = self.grad_lut_cache.get(&enc.cache_key) {
            entry
        } else {
            let level = self.simd_level;
            let lut_slice: &[[f32; 4]] = dispatch!(level, simd => enc.f32_lut(simd).lut());
            let entry = if let Some(&first) = lut_slice.first()
                && lut_slice.iter().all(|c| {
                    (c[0] - first[0]).abs() <= 1e-4
                        && (c[1] - first[1]).abs() <= 1e-4
                        && (c[2] - first[2]).abs() <= 1e-4
                        && (c[3] - first[3]).abs() <= 1e-4
                }) {
                CachedGradLut::Constant {
                    color: first,
                    lut_start: None,
                }
            } else {
                let start = (self.grad_lut_f16.len() / 4) as u32;
                let width = lut_slice.len().min(u16::MAX as usize) as u32;
                self.grad_lut_f16.reserve(lut_slice.len() * 4);
                for rgba in &lut_slice[..width as usize] {
                    self.grad_lut_f16.push(f32_to_f16_bits(rgba[0]));
                    self.grad_lut_f16.push(f32_to_f16_bits(rgba[1]));
                    self.grad_lut_f16.push(f32_to_f16_bits(rgba[2]));
                    self.grad_lut_f16.push(f32_to_f16_bits(rgba[3]));
                }
                CachedGradLut::Varying { start, width }
            };
            self.grad_lut_cache.insert(enc.cache_key.clone(), entry);
            entry
        };

        // 常量渐变（全部 LUT 纹素 RGBA 相同）：
        // - 对全平面有效的线性/锥形/良态径向渐变直接折叠为 `SolidF32`（零 LUT 占用、零 f16 量化偏差、零 TPDF 抖动）；
        // - 对可能存在锥外透明裁剪的退化径向渐变（`Strip`/`OnCircle`/`General`）保留几何求值并置位 `SS_GRAD_FLAG_CONSTANT` 跳过抖动。
        let (lut_start, lut_width, const_flag) = match cached {
            CachedGradLut::Constant {
                color: rgba_pm,
                lut_start,
            } => {
                let always_valid = matches!(
                    enc.kind,
                    EncodedKind::Linear(_)
                        | EncodedKind::Sweep(_)
                        | EncodedKind::Radial(
                            RadialKind::Radial { .. }
                                | RadialKind::Focal {
                                    kind: FocalKind::WellBehaved,
                                    ..
                                }
                        )
                );
                if always_valid {
                    return self.encode_solid_f32_premul(rgba_pm);
                }
                let start = match lut_start {
                    Some(s) => s,
                    None => {
                        let s = (self.grad_lut_f16.len() / 4) as u32;
                        self.grad_lut_f16.push(f32_to_f16_bits(rgba_pm[0]));
                        self.grad_lut_f16.push(f32_to_f16_bits(rgba_pm[1]));
                        self.grad_lut_f16.push(f32_to_f16_bits(rgba_pm[2]));
                        self.grad_lut_f16.push(f32_to_f16_bits(rgba_pm[3]));
                        self.grad_lut_cache.insert(
                            enc.cache_key.clone(),
                            CachedGradLut::Constant {
                                color: rgba_pm,
                                lut_start: Some(s),
                            },
                        );
                        s
                    }
                };
                (start, 1_u32, SS_GRAD_FLAG_CONSTANT)
            }
            CachedGradLut::Varying { start, width } => (start, width, 0_u32),
        };

        let [a, b, c, d, tx, ty] = enc.transform.as_coeffs();
        let [dither_dx, dither_dy] = self.dither_offset;
        let extend_bits = match enc.extend {
            Extend::Pad => 0_u32,
            Extend::Repeat => 1_u32,
            Extend::Reflect => 2_u32,
        };
        let pidx = self.paint_words.len() as u32;
        let v0 = [
            (a as f32).to_bits(),
            (b as f32).to_bits(),
            (c as f32).to_bits(),
            (d as f32).to_bits(),
        ];

        match &enc.kind {
            EncodedKind::Linear(_) => {
                let meta = (lut_width & 0xffff) | (extend_bits << 16) | const_flag;
                self.paint_words.push(v0);
                self.paint_words.push([
                    (tx as f32).to_bits(),
                    (ty as f32).to_bits(),
                    lut_start,
                    meta,
                ]);
                self.paint_words
                    .push([dither_dx.to_bits(), dither_dy.to_bits(), 0, 0]);
                EncodedStripPaint {
                    paint_idx_and_kind: GpuStrip::pack_paint_idx_and_kind(
                        StripPaintKind::LinearGradient,
                        pidx,
                    ),
                    layer_meta: 0,
                    image_texture_id: None,
                }
            }
            EncodedKind::Radial(rk) => {
                let (radial_kind, negate_root, param, scale, bias) = match *rk {
                    RadialKind::Radial { bias, scale } => (0_u32, 0_u32, 0.0_f32, scale, bias),
                    RadialKind::Strip { scaled_r0_squared } => {
                        (1_u32, 0_u32, scaled_r0_squared, 1.0_f32, 0.0_f32)
                    }
                    RadialKind::Focal {
                        kind,
                        fp0,
                        scale,
                        bias,
                    } => match kind {
                        FocalKind::WellBehaved => (0_u32, 0_u32, fp0, scale, bias),
                        FocalKind::OnCircle => (2_u32, 0_u32, fp0, scale, bias),
                        FocalKind::General { negate_root } => {
                            (3_u32, u32::from(negate_root), fp0, scale, bias)
                        }
                    },
                };
                let meta = (lut_width & 0xffff)
                    | (extend_bits << 16)
                    | (radial_kind << 18)
                    | (negate_root << 20)
                    | const_flag;
                self.paint_words.push(v0);
                self.paint_words.push([
                    (tx as f32).to_bits(),
                    (ty as f32).to_bits(),
                    lut_start,
                    meta,
                ]);
                self.paint_words
                    .push([param.to_bits(), scale.to_bits(), bias.to_bits(), 0]);
                self.paint_words
                    .push([dither_dx.to_bits(), dither_dy.to_bits(), 0, 0]);
                EncodedStripPaint {
                    paint_idx_and_kind: GpuStrip::pack_paint_idx_and_kind(
                        StripPaintKind::RadialGradient,
                        pidx,
                    ),
                    layer_meta: 0,
                    image_texture_id: None,
                }
            }
            EncodedKind::Sweep(sk) => {
                let meta = (lut_width & 0xffff) | (extend_bits << 16) | const_flag;
                self.paint_words.push(v0);
                self.paint_words.push([
                    (tx as f32).to_bits(),
                    (ty as f32).to_bits(),
                    lut_start,
                    meta,
                ]);
                self.paint_words.push([
                    sk.start_angle.to_bits(),
                    sk.inv_angle_delta.to_bits(),
                    dither_dx.to_bits(),
                    dither_dy.to_bits(),
                ]);
                EncodedStripPaint {
                    paint_idx_and_kind: GpuStrip::pack_paint_idx_and_kind(
                        StripPaintKind::SweepGradient,
                        pidx,
                    ),
                    layer_meta: 0,
                    image_texture_id: None,
                }
            }
        }
    }

    /// 编码解析等径圆角模糊阴影画刷（支持外阴影与 `inset` 内阴影，可任意裁切与变换）。
    #[cfg_attr(not(feature = "shadows"), allow(dead_code))]
    pub(crate) fn encode_blurred_rounded_rect(
        &mut self,
        rect: KurboRect,
        color: AlphaColor<Srgb>,
        radius: f32,
        std_dev: f32,
        invert: bool,
        effective_paint_transform: Affine,
    ) -> Option<EncodedStripPaint> {
        let br = BlurredRoundedRectangle {
            rect: rect.abs(),
            color,
            radius,
            std_dev,
            invert,
        };
        self.tmp_encoded_paints.clear();
        let paint = br.encode_into(
            &mut self.tmp_encoded_paints,
            effective_paint_transform,
            None,
        )?;
        let Paint::Indexed(idx) = paint else {
            return None;
        };
        let EncodedPaint::BlurredRoundedRect(enc) = &self.tmp_encoded_paints[idx.index()] else {
            return None;
        };
        let [a, b, c, d, tx, ty] = enc.transform.as_coeffs();
        let pm_u8 = enc.color.as_premul_rgba8().to_u8_array();
        let pidx = self.paint_words.len() as u32;
        self.paint_words.push([
            (a as f32).to_bits(),
            (b as f32).to_bits(),
            (c as f32).to_bits(),
            (d as f32).to_bits(),
        ]);
        self.paint_words.push([
            (tx as f32).to_bits(),
            (ty as f32).to_bits(),
            pack_rgba8_u32(pm_u8),
            u32::from(enc.invert),
        ]);
        self.paint_words.push([
            enc.exponent.to_bits(),
            enc.recip_exponent.to_bits(),
            enc.scale.to_bits(),
            enc.std_dev_inv.to_bits(),
        ]);
        self.paint_words.push([
            enc.min_edge.to_bits(),
            enc.w.to_bits(),
            enc.h.to_bits(),
            enc.r1.to_bits(),
        ]);
        self.paint_words
            .push([enc.width.to_bits(), enc.height.to_bits(), 0, 0]);
        Some(EncodedStripPaint {
            paint_idx_and_kind: GpuStrip::pack_paint_idx_and_kind(
                StripPaintKind::BlurredRoundedRect,
                pidx,
            ),
            layer_meta: 0,
            image_texture_id: None,
        })
    }

    /// 编码外部纹理/2D 图像画刷（含 `PaintTextureRegion` 半纹素防渗色夹紧与精确 `f64` 逆变换）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_image_brush(
        &mut self,
        texture_id: u64,
        tex_size: (u32, u32),
        region: PaintTextureRegion,
        effective_paint_transform: Affine,
        alpha: f32,
        use_linear: bool,
        alpha_mode: ExternalAlphaMode,
        source_is_srgb: bool,
    ) -> Option<EncodedStripPaint> {
        let tw = tex_size.0;
        let th = tex_size.1;
        if tw == 0 || th == 0 {
            return None;
        }
        let inv = effective_paint_transform.inverse();
        if !inv.is_finite() {
            return None;
        }
        let (rx0, ry0, crop) = match region {
            PaintTextureRegion::Full => (0.0_f64, 0.0_f64, None),
            PaintTextureRegion::Rect(r) => {
                let w = u32::from(r.x1.saturating_sub(r.x0));
                let h = u32::from(r.y1.saturating_sub(r.y0));
                if w == 0 || h == 0 {
                    return None;
                }
                (
                    f64::from(r.x0),
                    f64::from(r.y0),
                    Some(zenui_gpu::RectU32::new(
                        u32::from(r.x0),
                        u32::from(r.y0),
                        w,
                        h,
                    )),
                )
            }
        };
        let (_, uv_clamp) = external_uv_and_clamp(tw, th, crop);
        let scene_to_uv = Affine::scale_non_uniform(1.0 / f64::from(tw), 1.0 / f64::from(th))
            * Affine::translate((rx0, ry0))
            * inv;
        let [a, b, c, d, tx, ty] = scene_to_uv.as_coeffs();
        let alpha_bits = match alpha_mode {
            ExternalAlphaMode::Premultiplied => 0_u32,
            ExternalAlphaMode::Straight => 1_u32,
            ExternalAlphaMode::Opaque => 2_u32,
        };
        let use_trilinear = use_linear && crop.is_none();
        let flags = u32::from(use_linear)
            | (alpha_bits << 1)
            | (u32::from(source_is_srgb) << 3)
            | (u32::from(use_trilinear) << 4);
        let pidx = self.paint_words.len() as u32;
        self.paint_words.push([
            (a as f32).to_bits(),
            (b as f32).to_bits(),
            (c as f32).to_bits(),
            (d as f32).to_bits(),
        ]);
        self.paint_words.push([
            (tx as f32).to_bits(),
            (ty as f32).to_bits(),
            alpha.clamp(0.0, 1.0).to_bits(),
            flags,
        ]);
        self.paint_words.push([
            uv_clamp[0].to_bits(),
            uv_clamp[1].to_bits(),
            uv_clamp[2].to_bits(),
            uv_clamp[3].to_bits(),
        ]);
        self.paint_words.push([0, 0, 0, 0]);
        Some(EncodedStripPaint {
            paint_idx_and_kind: GpuStrip::pack_paint_idx_and_kind(StripPaintKind::ImageBrush, pidx),
            layer_meta: 0,
            image_texture_id: Some(texture_id),
        })
    }

    /// 将 `StripGenerator` 产出的 [`StripStorage`] 写入当前批次，自动纵向合批连续同宽实心带，返回新增实例区间。
    pub(crate) fn push_strip_storage(
        &mut self,
        storage: &StripStorage,
        tile_bounds: RectU16,
        paint: EncodedStripPaint,
        clip_slot: u16,
    ) -> Range<u32> {
        let start_idx = self.strip_count;
        if storage.strips.len() < 2 || tile_bounds.is_empty() {
            return start_idx..start_idx;
        }
        let base_alpha_word = self.alphas_u32.len() as u32;
        let (alpha_chunks, _) = storage.alphas.as_chunks::<4>();
        self.alphas_u32.reserve(alpha_chunks.len());
        for &col in alpha_chunks {
            self.alphas_u32.push(u32::from_le_bytes(col));
        }
        let max_alpha_words = self.alphas_u32.len() as u32;

        self.dense_runs_prev.clear();
        self.dense_runs_curr.clear();
        let mut last_dense_row: Option<u16> = None;

        struct EmitCtx<'a> {
            strip_bytes: &'a mut Vec<u8>,
            strip_count: &'a mut u32,
            base_alpha_word: u32,
            max_alpha_words: u32,
            paint: EncodedStripPaint,
            clip_slot: u16,
            dense_runs_prev: &'a mut Vec<(u16, u16, u16, u32)>,
            dense_runs_curr: &'a mut Vec<(u16, u16, u16, u32)>,
            last_dense_row: &'a mut Option<u16>,
        }

        let mut ctx = EmitCtx {
            strip_bytes: &mut self.strip_bytes,
            strip_count: &mut self.strip_count,
            base_alpha_word,
            max_alpha_words,
            paint,
            clip_slot,
            dense_runs_prev: &mut self.dense_runs_prev,
            dense_runs_curr: &mut self.dense_runs_curr,
            last_dense_row: &mut last_dense_row,
        };

        visit_strip_fill_segments(
            &storage.strips,
            tile_bounds,
            &mut ctx,
            |c, seg: StripAlphaFillSegment| {
                let x = seg.x0();
                let y = seg.y();
                let w = seg.x1().saturating_sub(x);
                let h = Tile::HEIGHT;
                if w == 0 || h == 0 {
                    return;
                }
                let alpha_word = c.base_alpha_word.saturating_add(seg.alpha_idx / 4);
                // 守卫 CPU->GPU 索引不变量，杜绝越界读取 `ss_alphas`。
                if alpha_word.saturating_add(u32::from(w)) > c.max_alpha_words {
                    return;
                }
                let strip = GpuStrip {
                    x,
                    y,
                    w,
                    h,
                    alpha_offset: alpha_word,
                    paint_idx_and_kind: c.paint.paint_idx_and_kind,
                    clip_slot_and_flags: GpuStrip::pack_clip_slot_and_flags(c.clip_slot, 0),
                    layer_meta: c.paint.layer_meta,
                };
                strip.write_le_bytes(c.strip_bytes);
                *c.strip_count += 1;
            },
            |c, seg: StripFillSegment| {
                let x = seg.x0();
                let y = seg.y();
                let w = seg.x1().saturating_sub(x);
                let h = Tile::HEIGHT;
                if w == 0 || h == 0 {
                    return;
                }
                if *c.last_dense_row != Some(seg.tile_y) {
                    if *c.last_dense_row == seg.tile_y.checked_sub(1) {
                        std::mem::swap(c.dense_runs_prev, c.dense_runs_curr);
                        c.dense_runs_curr.clear();
                    } else {
                        c.dense_runs_prev.clear();
                        c.dense_runs_curr.clear();
                    }
                    *c.last_dense_row = Some(seg.tile_y);
                }
                // 若上一行存在完全同 `(x, w)` 的实心带且高度不溢出 `u16`，原地拉高实例 `h` 节省顶点。
                if let Some(pos) = c
                    .dense_runs_prev
                    .iter()
                    .position(|&(px, pw, py_end, _)| px == x && pw == w && py_end == y)
                {
                    let (_, _, _, prev_idx) = c.dense_runs_prev.swap_remove(pos);
                    let byte_off = (prev_idx as usize) * STRIP_INSTANCE_STRIDE + 4;
                    let wh = u32::from_le_bytes([
                        c.strip_bytes[byte_off],
                        c.strip_bytes[byte_off + 1],
                        c.strip_bytes[byte_off + 2],
                        c.strip_bytes[byte_off + 3],
                    ]);
                    let old_h = ((wh >> 16) & 0xffff) as u16;
                    if let Some(new_h) = old_h.checked_add(h)
                        && let Some(new_y_end) = y.checked_add(h)
                    {
                        let new_wh = (wh & 0xffff) | (u32::from(new_h) << 16);
                        c.strip_bytes[byte_off..byte_off + 4]
                            .copy_from_slice(&new_wh.to_le_bytes());
                        c.dense_runs_curr.push((x, w, new_y_end, prev_idx));
                        return;
                    }
                }
                let idx = *c.strip_count;
                let strip = GpuStrip {
                    x,
                    y,
                    w,
                    h,
                    alpha_offset: ALPHA_OFFSET_DENSE,
                    paint_idx_and_kind: c.paint.paint_idx_and_kind,
                    clip_slot_and_flags: GpuStrip::pack_clip_slot_and_flags(
                        c.clip_slot,
                        STRIP_FLAG_DENSE,
                    ),
                    layer_meta: c.paint.layer_meta,
                };
                strip.write_le_bytes(c.strip_bytes);
                *c.strip_count += 1;
                if let Some(y_end) = y.checked_add(h) {
                    c.dense_runs_curr.push((x, w, y_end, idx));
                }
            },
        );

        start_idx..self.strip_count
    }

    /// 便捷发射一个全实心轴对齐物理像素矩形条带（供纯色/渐变/模糊填充快路径与单测使用）。
    pub(crate) fn push_dense_rect_strip(
        &mut self,
        x: u16,
        y: u16,
        w: u16,
        h: u16,
        paint: EncodedStripPaint,
        clip_slot: u16,
    ) -> Range<u32> {
        let start = self.strip_count;
        if w == 0 || h == 0 {
            return start..start;
        }
        let strip = GpuStrip {
            x,
            y,
            w,
            h,
            alpha_offset: ALPHA_OFFSET_DENSE,
            paint_idx_and_kind: paint.paint_idx_and_kind,
            clip_slot_and_flags: GpuStrip::pack_clip_slot_and_flags(clip_slot, STRIP_FLAG_DENSE),
            layer_meta: paint.layer_meta,
        };
        strip.write_le_bytes(&mut self.strip_bytes);
        self.strip_count += 1;
        start..self.strip_count
    }

    pub(crate) fn strip_bytes(&self) -> &[u8] {
        &self.strip_bytes
    }

    pub(crate) fn alphas_u32(&self) -> &[u32] {
        &self.alphas_u32
    }

    pub(crate) fn paint_words(&self) -> &[[u32; 4]] {
        &self.paint_words
    }

    pub(crate) fn grad_lut_f16(&self) -> &[u16] {
        &self.grad_lut_f16
    }

    pub(crate) fn clip_slot_words(&self) -> &[[f32; 4]] {
        &self.clip_slot_words
    }
}

/// 单次 `SparseStrips` 分派专用的隔离 GPU 上传槽位；同帧多次分派各自占用不同槽位，
/// 杜绝单提交命令缓冲区内后序离屏分派覆写先序已录制 Pass 依赖的顶点/存储缓冲或渐变 LUT。
#[derive(Default)]
struct SparseStripUploadSlot {
    strip_vb: Option<BufferId>,
    strip_vb_cap: u64,
    alphas_sb: Option<BufferId>,
    alphas_sb_cap: u64,
    paint_sb: Option<BufferId>,
    paint_sb_cap: u64,
    clip_slots_sb: Option<BufferId>,
    clip_slots_sb_cap: u64,
    grad_lut_tex: Option<TextureId>,
    grad_lut_view: Option<TextureViewId>,
    grad_lut_height: u32,
    res_bg: Option<BindGroupId>,
}

impl SparseStripUploadSlot {
    fn destroy(&mut self, device: &PlatformDevice) {
        if let Some(bg) = self.res_bg.take() {
            device.destroy_bind_group(bg);
        }
        if let Some(v) = self.grad_lut_view.take() {
            device.destroy_texture_view(v);
        }
        if let Some(t) = self.grad_lut_tex.take() {
            device.destroy_texture(t);
        }
        for b in [
            self.strip_vb.take(),
            self.alphas_sb.take(),
            self.paint_sb.take(),
            self.clip_slots_sb.take(),
        ]
        .into_iter()
        .flatten()
        {
            device.destroy_buffer(b);
        }
        self.strip_vb_cap = 0;
        self.alphas_sb_cap = 0;
        self.paint_sb_cap = 0;
        self.clip_slots_sb_cap = 0;
        self.grad_lut_height = 0;
    }
}

/// 超过该连续帧数后按近期峰值回收尾部多余上传槽位，防止瞬时深层滤镜尖峰长期占用显存。
const UPLOAD_SLOT_TRIM_FRAMES: u32 = 60;

/// GPU 侧内联 `SparseStrips` 管线与单提交安全的多槽位上传池（严格子先父后析构）。
pub(super) struct SparseStripPipelines {
    device: PlatformDevice,
    format: TextureFormat,
    vp_bgl: BindSlotLayoutId,
    image_bgl: BindSlotLayoutId,
    res_bgl: BindSlotLayoutId,
    main_pipeline: Option<RenderPipelineId>,
    image_pipeline: Option<RenderPipelineId>,
    slots: Vec<SparseStripUploadSlot>,
    active_slot_cursor: usize,
    peak_slots_in_window: usize,
    trim_idle_frames: u32,
    grad_lut_width: u32,
    grad_lut_width_bits: u32,
    scratch_bytes: Vec<u8>,
}

impl Drop for SparseStripPipelines {
    fn drop(&mut self) {
        for p in [self.main_pipeline, self.image_pipeline]
            .into_iter()
            .flatten()
        {
            self.device.destroy_render_pipeline(p);
        }
        for slot in &mut self.slots {
            slot.destroy(&self.device);
        }
        self.slots.clear();
        self.device.destroy_bind_slot_layout(self.res_bgl);
    }
}

/// 已上传至 GPU、可供主通道或离屏隔离层直接绑定的 `SparseStrips` 资源快照。
#[derive(Clone, Copy, Debug)]
pub(super) struct UploadedSparseStrips {
    pub(super) strip_vb: BufferId,
    pub(super) alphas_sb: BufferId,
    pub(super) res_bg: BindGroupId,
    pub(super) lut_width_bits: u32,
}

impl SparseStripPipelines {
    pub(super) fn new(
        device: &PlatformDevice,
        format: TextureFormat,
        vp_bgl: BindSlotLayoutId,
        image_bgl: BindSlotLayoutId,
    ) -> Self {
        let res_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui sparse strips res bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 4 },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                    },
                    StaticBindSlotEntry {
                        binding: 2,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: false },
                    },
                    StaticBindSlotEntry {
                        binding: 3,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 32 },
                    },
                ],
            })
            .expect("sparse strips res bgl");

        let max_dim = device
            .capabilities()
            .max_texture_dimension_2d
            .clamp(256, MAX_GRAD_LUT_TEX_WIDTH);
        let lut_w = if max_dim.is_power_of_two() {
            max_dim
        } else {
            max_dim.next_power_of_two() >> 1
        };
        let lut_w_bits = lut_w.trailing_zeros();

        Self {
            device: device.clone(),
            format,
            vp_bgl,
            image_bgl,
            res_bgl,
            main_pipeline: None,
            image_pipeline: None,
            slots: Vec::new(),
            active_slot_cursor: 0,
            peak_slots_in_window: 0,
            trim_idle_frames: 0,
            grad_lut_width: lut_w,
            grad_lut_width_bits: lut_w_bits,
            scratch_bytes: Vec::with_capacity(4096),
        }
    }

    /// 帧初归零槽位游标并在连续空闲窗口期满后回收尾部闲置槽位（每帧严格调用一次）。
    pub(super) fn begin_frame(&mut self) {
        let used = self.active_slot_cursor;
        self.active_slot_cursor = 0;
        if used < self.slots.len() {
            self.peak_slots_in_window = self.peak_slots_in_window.max(used);
            self.trim_idle_frames = self.trim_idle_frames.saturating_add(1);
            if self.trim_idle_frames >= UPLOAD_SLOT_TRIM_FRAMES {
                let keep = self.peak_slots_in_window.max(1);
                for mut dropped in self.slots.drain(keep..) {
                    dropped.destroy(&self.device);
                }
                self.peak_slots_in_window = 0;
                self.trim_idle_frames = 0;
            }
        } else {
            self.peak_slots_in_window = 0;
            self.trim_idle_frames = 0;
        }
    }

    pub(super) const fn lut_width_bits(&self) -> u32 {
        self.grad_lut_width_bits
    }

    pub(super) fn ensure_main_pipeline(&mut self) -> RenderPipelineId {
        *self.main_pipeline.get_or_insert_with(|| {
            self.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("zenui sparse strips pipeline"),
                    bind_slot_layouts: &[self.vp_bgl, self.res_bgl],
                    root_constants_bytes: 0,
                    shader: ShaderModuleDescriptor {
                        label: Some("zenui sparse strips shader"),
                        source: ShaderSourcePayload::Aot(aot_shaders::SPARSE_STRIPS_MAIN.payload()),
                        vertex_entry: Some("vs_sparse_strip"),
                        fragment_entry: Some("fs_sparse_strip"),
                        compute_entry: None,
                        sha256: Some(aot_shaders::SPARSE_STRIPS_MAIN.artifact_sha256),
                    },
                    vertex_buffers: &[VertexBufferLayout {
                        array_stride: GPU_STRIP_STRIDE,
                        step_mode: VertexStepMode::Instance,
                        attributes: &GPU_STRIP_ATTRS,
                    }],
                    topology: PrimitiveTopology::TriangleStrip,
                    color_targets: &[ColorTargetState {
                        format: self.format,
                        blend: BlendMode::PremultipliedSrcOver,
                        write_mask: ColorWrites::ALL,
                    }],
                    depth_stencil: None,
                })
                .expect("sparse strips pipeline")
        })
    }

    pub(super) fn ensure_image_pipeline(&mut self) -> RenderPipelineId {
        *self.image_pipeline.get_or_insert_with(|| {
            self.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("zenui sparse strips image pipeline"),
                    bind_slot_layouts: &[self.vp_bgl, self.res_bgl, self.image_bgl],
                    root_constants_bytes: 0,
                    shader: ShaderModuleDescriptor {
                        label: Some("zenui sparse strips image shader"),
                        source: ShaderSourcePayload::Aot(
                            aot_shaders::SPARSE_STRIPS_IMAGE.payload(),
                        ),
                        vertex_entry: Some("vs_sparse_strip"),
                        fragment_entry: Some("fs_sparse_strip_image"),
                        compute_entry: None,
                        sha256: Some(aot_shaders::SPARSE_STRIPS_IMAGE.artifact_sha256),
                    },
                    vertex_buffers: &[VertexBufferLayout {
                        array_stride: GPU_STRIP_STRIDE,
                        step_mode: VertexStepMode::Instance,
                        attributes: &GPU_STRIP_ATTRS,
                    }],
                    topology: PrimitiveTopology::TriangleStrip,
                    color_targets: &[ColorTargetState {
                        format: self.format,
                        blend: BlendMode::PremultipliedSrcOver,
                        write_mask: ColorWrites::ALL,
                    }],
                    depth_stencil: None,
                })
                .expect("sparse strips image pipeline")
        })
    }

    /// 将单次矢量分派的全部稀疏条带、alpha 存储缓冲、画刷表、裁剪槽位表与 1D FP16 梯度 LUT
    /// 上传至本帧下一个隔离槽位；同帧多次分派互不覆写，单次提交内完全并发安全。
    pub(super) fn upload_batch(
        &mut self,
        batch: &SparseStripBatch,
    ) -> Option<UploadedSparseStrips> {
        if batch.is_empty() {
            return None;
        }
        let slot_idx = self.active_slot_cursor;
        self.active_slot_cursor += 1;
        if slot_idx >= self.slots.len() {
            self.slots.push(SparseStripUploadSlot::default());
        }
        let slot = &mut self.slots[slot_idx];
        let alphas_need = ((batch.alphas_u32().len() * 4) as u64).max(4);
        let paints_need = ((batch.paint_words().len() * 16) as u64).max(16);
        let clips_need = ((batch.clip_slot_words().len() * 16) as u64).max(32);
        let lut_w = self.grad_lut_width;
        let texel_count = (batch.grad_lut_f16().len() / 4).max(1) as u32;
        let req_h = texel_count.div_ceil(lut_w).max(1);
        let will_realloc_res = slot.alphas_sb.is_none()
            || alphas_need > slot.alphas_sb_cap
            || slot.paint_sb.is_none()
            || paints_need > slot.paint_sb_cap
            || slot.clip_slots_sb.is_none()
            || clips_need > slot.clip_slots_sb_cap
            || slot.grad_lut_tex.is_none()
            || req_h > slot.grad_lut_height;
        // 严格子先父后：若任一被 `res_bg` 引用的存储缓冲或 LUT 纹理即将重建，先销毁旧 `res_bg` 再释放旧资源。
        if will_realloc_res && let Some(old_bg) = slot.res_bg.take() {
            self.device.destroy_bind_group(old_bg);
        }
        let mut bg_dirty = slot.res_bg.is_none();

        // 1. 24 B 实例顶点缓冲
        let strip_bytes = batch.strip_bytes();
        ensure_growable_buffer(
            &self.device,
            &mut slot.strip_vb,
            &mut slot.strip_vb_cap,
            strip_bytes,
            GPU_STRIP_STRIDE * 64,
            BufferUsages::VERTEX | BufferUsages::COPY_DST,
            "zenui sparse strip instances",
        );

        // 2. 只读存储缓冲：alphas（至少 1 个 u32）
        self.scratch_bytes.clear();
        if batch.alphas_u32().is_empty() {
            self.scratch_bytes.extend_from_slice(&0_u32.to_le_bytes());
        } else {
            self.scratch_bytes.reserve(batch.alphas_u32().len() * 4);
            for &w in batch.alphas_u32() {
                self.scratch_bytes.extend_from_slice(&w.to_le_bytes());
            }
        }
        if ensure_growable_buffer(
            &self.device,
            &mut slot.alphas_sb,
            &mut slot.alphas_sb_cap,
            &self.scratch_bytes,
            256,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
            "zenui sparse strip alphas",
        ) {
            bg_dirty = true;
        }

        // 3. 只读存储缓冲：paint_table（至少 1 个 vec4<u32>）
        self.scratch_bytes.clear();
        if batch.paint_words().is_empty() {
            self.scratch_bytes.extend_from_slice(&[0_u8; 16]);
        } else {
            self.scratch_bytes.reserve(batch.paint_words().len() * 16);
            for w in batch.paint_words() {
                for lane in w {
                    self.scratch_bytes.extend_from_slice(&lane.to_le_bytes());
                }
            }
        }
        if ensure_growable_buffer(
            &self.device,
            &mut slot.paint_sb,
            &mut slot.paint_sb_cap,
            &self.scratch_bytes,
            256,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
            "zenui sparse strip paints",
        ) {
            bg_dirty = true;
        }

        // 4. 只读存储缓冲：clip_slots（至少 2 个 vec4<f32> = 32 B）
        self.scratch_bytes.clear();
        if batch.clip_slot_words().is_empty() {
            self.scratch_bytes.extend_from_slice(&[0_u8; 32]);
        } else {
            self.scratch_bytes
                .reserve(batch.clip_slot_words().len() * 16);
            for w in batch.clip_slot_words() {
                for lane in w {
                    self.scratch_bytes.extend_from_slice(&lane.to_le_bytes());
                }
            }
        }
        if ensure_growable_buffer(
            &self.device,
            &mut slot.clip_slots_sb,
            &mut slot.clip_slots_sb_cap,
            &self.scratch_bytes,
            128,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
            "zenui sparse strip clip slots",
        ) {
            bg_dirty = true;
        }

        // 5. 1D FP16 梯度 LUT 2D 纹理（Rgba16Float，行宽固定为 2^grad_lut_width_bits）
        if slot.grad_lut_tex.is_none() || req_h > slot.grad_lut_height {
            let new_h = req_h
                .next_power_of_two()
                .min(self.device.capabilities().max_texture_dimension_2d);
            if let Some(bg) = slot.res_bg.take() {
                self.device.destroy_bind_group(bg);
            }
            if let Some(v) = slot.grad_lut_view.take() {
                self.device.destroy_texture_view(v);
            }
            if let Some(t) = slot.grad_lut_tex.take() {
                self.device.destroy_texture(t);
            }
            let tex = self
                .device
                .create_texture(&TextureDescriptor::d2(
                    Some("zenui sparse strip fp16 grad lut"),
                    lut_w,
                    new_h,
                    TextureFormat::Rgba16Float,
                    TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                ))
                .expect("fp16 grad lut texture");
            let view = self
                .device
                .create_texture_view(tex, &TextureViewDescriptor::default())
                .expect("fp16 grad lut view");
            slot.grad_lut_tex = Some(tex);
            slot.grad_lut_view = Some(view);
            slot.grad_lut_height = new_h;
            bg_dirty = true;
        }
        if !batch.grad_lut_f16().is_empty() {
            let total_rows = req_h.min(slot.grad_lut_height);
            let total_texels = (lut_w as usize) * (total_rows as usize);
            let total_bytes = total_texels * 8;
            self.scratch_bytes.clear();
            self.scratch_bytes.reserve(total_bytes);
            let max_u16 = (total_texels * 4).min(batch.grad_lut_f16().len());
            for &h16 in &batch.grad_lut_f16()[..max_u16] {
                self.scratch_bytes.extend_from_slice(&h16.to_le_bytes());
            }
            self.scratch_bytes.resize(total_bytes, 0);
            self.device
                .write_texture_region(
                    TextureCopyOrigin {
                        texture: slot.grad_lut_tex.expect("grad lut tex"),
                        mip_level: 0,
                        origin: Origin3d::ZERO,
                    },
                    &self.scratch_bytes,
                    TextureDataLayout {
                        offset: 0,
                        bytes_per_row: lut_w * 8,
                        rows_per_image: Some(total_rows),
                    },
                    Extent3d::d2(lut_w, total_rows),
                )
                .expect("fp16 grad lut upload");
        }

        if bg_dirty {
            if let Some(old) = slot.res_bg.take() {
                self.device.destroy_bind_group(old);
            }
            let bg = self
                .device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui sparse strips res bg"),
                    layout: self.res_bgl,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::Buffer {
                                buffer: slot.alphas_sb.expect("alphas sb"),
                                offset: 0,
                                size: None,
                            },
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::Buffer {
                                buffer: slot.paint_sb.expect("paint sb"),
                                offset: 0,
                                size: None,
                            },
                        },
                        BindSlotEntry {
                            binding: 2,
                            resource: BindSlotResource::TextureView(
                                slot.grad_lut_view.expect("grad lut view"),
                            ),
                        },
                        BindSlotEntry {
                            binding: 3,
                            resource: BindSlotResource::Buffer {
                                buffer: slot.clip_slots_sb.expect("clip slots sb"),
                                offset: 0,
                                size: None,
                            },
                        },
                    ],
                })
                .expect("sparse strips res bg");
            slot.res_bg = Some(bg);
        }

        Some(UploadedSparseStrips {
            strip_vb: slot.strip_vb.expect("strip vb"),
            alphas_sb: slot.alphas_sb.expect("alphas sb"),
            res_bg: slot.res_bg.expect("res bg"),
            lut_width_bits: self.grad_lut_width_bits,
        })
    }

    /// 在已开启的 `RenderPass`（可与 Tier-0 SDF 共享同一通道）中内联录制一段 `SparseStrips` 绘制。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_run_in_open_pass(
        &mut self,
        recorder: &mut impl CommandRecorder,
        uploaded: UploadedSparseStrips,
        vp_bg: BindGroupId,
        vp_offset: u32,
        range: Range<u32>,
        image_bg: Option<BindGroupId>,
    ) {
        if range.start >= range.end {
            return;
        }
        if let Some(img_bg) = image_bg {
            let p = self.ensure_image_pipeline();
            recorder.set_pipeline(p);
            recorder.set_bind_slots(0, vp_bg, &[vp_offset]);
            recorder.set_bind_slots(1, uploaded.res_bg, &[]);
            recorder.set_bind_slots(2, img_bg, &[]);
        } else {
            let p = self.ensure_main_pipeline();
            recorder.set_pipeline(p);
            recorder.set_bind_slots(0, vp_bg, &[vp_offset]);
            recorder.set_bind_slots(1, uploaded.res_bg, &[]);
        }
        recorder.set_vertex_buffer(0, uploaded.strip_vb, 0, None);
        recorder.draw(0..4, range);
    }
}

fn ensure_growable_buffer(
    device: &impl RenderDevice,
    slot: &mut Option<BufferId>,
    cap: &mut u64,
    bytes: &[u8],
    min_cap: u64,
    usage: BufferUsages,
    label: &'static str,
) -> bool {
    let needed = (bytes.len() as u64).max(4);
    let mut reallocated = false;
    if needed > *cap || slot.is_none() {
        let new_cap = needed.next_power_of_two().max(min_cap);
        if let Some(old) = slot.take() {
            device.destroy_buffer(old);
        }
        *slot = Some(
            device
                .create_buffer(&BufferDescriptor {
                    label: Some(label),
                    size: new_cap,
                    usage,
                })
                .expect("sparse strip buffer"),
        );
        *cap = new_cap;
        reallocated = true;
    }
    if !bytes.is_empty() {
        device
            .write_buffer(slot.expect("buffer ready"), 0, bytes)
            .expect("sparse strip buffer upload");
    }
    reallocated
}

#[cfg(test)]
#[path = "sparse_strips_tests.rs"]
mod tests;

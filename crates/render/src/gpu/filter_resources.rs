//! 滤镜与蒙版共用的值类型、离屏瞬态纹理池、绑定组缓存、双线性高斯核与动态 Uniform 暂存器（`#![forbid(unsafe_code)]`）。
#![cfg_attr(not(feature = "effects"), allow(dead_code, unused_imports))]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    RenderDevice, TextureDescriptor, TextureFormat, TextureId, TextureUsages, TextureViewId,
    TransientResourceRole,
};
use zenui_style::cascade::FilterOp;

use super::PlatformDevice;

/// 单次色彩滤镜 pass 最多合并执行的连续色彩算子个数（与 WGSL `array<ColorOp, 16>` 对齐）。
pub(super) const MAX_COLOR_OPS_PER_PASS: usize = 16;

/// 硬件双线性分离高斯模糊的直接全分辨率标准差上限；超过时通过 2× 降采样金字塔有界执行。
pub(super) const DIRECT_BLUR_MAX_SIGMA: f32 = 4.0;

/// 线性配对高斯核单侧最大采样对数（覆至离散半径 48）。
pub(super) const MAX_LINEAR_BLUR_TAPS: usize = 24;

/// 高斯模糊、缩放与阴影的边界采样模式（`filter` 用 `Transparent`，`backdrop-filter` 用 `Clamp`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EdgeMode {
    Transparent,
    Clamp,
}

impl EdgeMode {
    pub(super) const fn as_f32(self) -> f32 {
        match self {
            Self::Transparent => 0.0,
            Self::Clamp => 1.0,
        }
    }
}

/// 离屏纹理中的整数矩形 slot（半开区间 `[x0, x1) × [y0, y1)`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AtlasSlot {
    pub(super) x0: u32,
    pub(super) y0: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl AtlasSlot {
    pub(super) const fn x1(self) -> u32 {
        self.x0 + self.width
    }

    pub(super) const fn y1(self) -> u32 {
        self.y0 + self.height
    }
}

/// 单个 CSS 色彩滤镜算子的 3×4 sRGB 矩阵与 alpha 乘子（按 W3C Filter Effects 1 逐算子夹紧）。
#[derive(Clone, Copy, Debug)]
pub(super) struct PackedColorOp {
    pub(super) row0: [f32; 4],
    pub(super) row1: [f32; 4],
    pub(super) row2: [f32; 4],
    pub(super) alpha_mul: f32,
}

impl PackedColorOp {
    /// 将任意色彩类 [`FilterOp`] 转换为精确的 W3C Filter Effects 1 算子；非色彩类返回 `None`。
    pub(super) fn from_filter_op(op: FilterOp) -> Option<Self> {
        match op {
            FilterOp::Brightness(f) => {
                let k = f.to_f32().max(0.0);
                Some(Self {
                    row0: [k, 0.0, 0.0, 0.0],
                    row1: [0.0, k, 0.0, 0.0],
                    row2: [0.0, 0.0, k, 0.0],
                    alpha_mul: 1.0,
                })
            }
            FilterOp::Contrast(f) => {
                let k = f.to_f32().max(0.0);
                let bias = 0.5 - 0.5 * k;
                Some(Self {
                    row0: [k, 0.0, 0.0, bias],
                    row1: [0.0, k, 0.0, bias],
                    row2: [0.0, 0.0, k, bias],
                    alpha_mul: 1.0,
                })
            }
            FilterOp::Invert(f) => {
                let p = f.to_f32().clamp(0.0, 1.0);
                let s = 1.0 - 2.0 * p;
                Some(Self {
                    row0: [s, 0.0, 0.0, p],
                    row1: [0.0, s, 0.0, p],
                    row2: [0.0, 0.0, s, p],
                    alpha_mul: 1.0,
                })
            }
            FilterOp::Opacity(f) => {
                let a = f.to_f32().clamp(0.0, 1.0);
                Some(Self {
                    row0: [1.0, 0.0, 0.0, 0.0],
                    row1: [0.0, 1.0, 0.0, 0.0],
                    row2: [0.0, 0.0, 1.0, 0.0],
                    alpha_mul: a,
                })
            }
            FilterOp::Grayscale(f) => {
                let q = 1.0 - f.to_f32().clamp(0.0, 1.0);
                Some(Self {
                    row0: [
                        0.2126 + 0.7874 * q,
                        0.7152 - 0.7152 * q,
                        0.0722 - 0.0722 * q,
                        0.0,
                    ],
                    row1: [
                        0.2126 - 0.2126 * q,
                        0.7152 + 0.2848 * q,
                        0.0722 - 0.0722 * q,
                        0.0,
                    ],
                    row2: [
                        0.2126 - 0.2126 * q,
                        0.7152 - 0.7152 * q,
                        0.0722 + 0.9278 * q,
                        0.0,
                    ],
                    alpha_mul: 1.0,
                })
            }
            FilterOp::Sepia(f) => {
                let q = 1.0 - f.to_f32().clamp(0.0, 1.0);
                Some(Self {
                    row0: [0.393 + 0.607 * q, 0.769 - 0.769 * q, 0.189 - 0.189 * q, 0.0],
                    row1: [0.349 - 0.349 * q, 0.686 + 0.314 * q, 0.168 - 0.168 * q, 0.0],
                    row2: [0.272 - 0.272 * q, 0.534 - 0.534 * q, 0.131 + 0.869 * q, 0.0],
                    alpha_mul: 1.0,
                })
            }
            FilterOp::Saturate(f) => {
                let s = f.to_f32().max(0.0);
                Some(Self {
                    row0: [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s, 0.0],
                    row1: [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s, 0.0],
                    row2: [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s, 0.0],
                    alpha_mul: 1.0,
                })
            }
            FilterOp::HueRotate(deg) => {
                let rad = (deg.to_f64_deg() * std::f64::consts::PI / 180.0) as f32;
                let (s, c) = rad.sin_cos();
                Some(Self {
                    row0: [
                        0.213 + 0.787 * c - 0.213 * s,
                        0.715 - 0.715 * c - 0.715 * s,
                        0.072 - 0.072 * c + 0.928 * s,
                        0.0,
                    ],
                    row1: [
                        0.213 - 0.213 * c + 0.143 * s,
                        0.715 + 0.285 * c + 0.140 * s,
                        0.072 - 0.072 * c - 0.283 * s,
                        0.0,
                    ],
                    row2: [
                        0.213 - 0.213 * c - 0.787 * s,
                        0.715 - 0.715 * c + 0.715 * s,
                        0.072 + 0.928 * c + 0.072 * s,
                        0.0,
                    ],
                    alpha_mul: 1.0,
                })
            }
            FilterOp::Blur(_) | FilterOp::DropShadow { .. } => None,
        }
    }
}

/// 池化离屏纹理的单调唯一编号，用于持久化纹理绑定组缓存及精确驱逐。
static NEXT_POOLED_TEXTURE_ID: AtomicU64 = AtomicU64::new(1);

/// 经 [`RenderDevice::acquire_transient_texture`] 管理的离屏瞬态纹理（离开作用域自动归还）。
pub(super) struct PooledTexture {
    device: PlatformDevice,
    pub(super) id: u64,
    pub(super) texture: TextureId,
    pub(super) view: TextureViewId,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: TextureFormat,
}

impl Drop for PooledTexture {
    fn drop(&mut self) {
        self.device
            .release_transient_texture(self.texture, self.view);
    }
}

impl PooledTexture {
    pub(super) fn create(
        device: &PlatformDevice,
        role: TransientResourceRole,
        format: TextureFormat,
        width: u32,
        height: u32,
        label: &str,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let (texture, view) = device
            .acquire_transient_texture(
                role,
                &TextureDescriptor::d2(
                    Some(label),
                    width,
                    height,
                    format,
                    TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::TEXTURE_BINDING
                        | TextureUsages::COPY_SRC
                        | TextureUsages::COPY_DST,
                ),
            )
            .expect("pooled transient texture");
        Self {
            device: device.clone(),
            id: NEXT_POOLED_TEXTURE_ID.fetch_add(1, Ordering::Relaxed),
            texture,
            view,
            width,
            height,
            format,
        }
    }

    pub(super) fn matches_at_least(&self, format: TextureFormat, min_w: u32, min_h: u32) -> bool {
        self.format == format
            && self.width >= min_w
            && self.height >= min_h
            // 避免窗口缩小后长期持有远超需求的超大纹理。
            && self.width <= min_w.saturating_mul(2).max(256)
            && self.height <= min_h.saturating_mul(2).max(256)
    }
}

/// 按池化纹理代际编号缓存的单/双纹理 `BindGroupId`，稳态帧零驱动分配且帧内替换退役保活、帧初/析构严格子先父后销毁。
pub(super) struct BindGroupCache {
    device: PlatformDevice,
    tex1: HashMap<u64, BindGroupId>,
    tex2: HashMap<(u64, u64), BindGroupId>,
    retired_bgs: Vec<BindGroupId>,
    retired_textures: Vec<PooledTexture>,
}

impl Drop for BindGroupCache {
    fn drop(&mut self) {
        self.clear();
    }
}

impl BindGroupCache {
    pub(super) fn new(device: &PlatformDevice) -> Self {
        Self {
            device: device.clone(),
            tex1: HashMap::new(),
            tex2: HashMap::new(),
            retired_bgs: Vec::new(),
            retired_textures: Vec::new(),
        }
    }

    pub(super) fn ensure_tex1(&mut self, layout: BindSlotLayoutId, tex: &PooledTexture) -> u64 {
        let id = tex.id;
        self.tex1.entry(id).or_insert_with(|| {
            self.device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui filter tex1 bg"),
                    layout,
                    entries: &[BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::TextureView(tex.view),
                    }],
                })
                .expect("filter tex1 bind group")
        });
        id
    }

    pub(super) fn ensure_tex2(
        &mut self,
        layout: BindSlotLayoutId,
        tex0: &PooledTexture,
        tex1: &PooledTexture,
    ) -> (u64, u64) {
        let key = (tex0.id, tex1.id);
        self.tex2.entry(key).or_insert_with(|| {
            self.device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui filter tex2 bg"),
                    layout,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::TextureView(tex0.view),
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::TextureView(tex1.view),
                        },
                    ],
                })
                .expect("filter tex2 bind group")
        });
        key
    }

    pub(super) fn get_tex1(&self, id: u64) -> BindGroupId {
        *self.tex1.get(&id).expect("tex1 bind group cached")
    }

    pub(super) fn get_tex2(&self, key: (u64, u64)) -> BindGroupId {
        *self.tex2.get(&key).expect("tex2 bind group cached")
    }

    pub(super) fn evict(&mut self, id: u64) {
        if let Some(bg) = self.tex1.remove(&id) {
            self.device.destroy_bind_group(bg);
        }
        let mut stale = Vec::new();
        self.tex2.retain(|&(a, b), &mut bg| {
            if a == id || b == id {
                stale.push(bg);
                false
            } else {
                true
            }
        });
        for bg in stale {
            self.device.destroy_bind_group(bg);
        }
    }

    /// 帧内替换扩容纹理时延迟退役：保留已录制 Pass 依赖的绑定组与底层纹理至下帧初再按子先父后释放。
    pub(super) fn retire_texture(&mut self, old: PooledTexture) {
        let id = old.id;
        if let Some(bg) = self.tex1.remove(&id) {
            self.retired_bgs.push(bg);
        }
        let retired = &mut self.retired_bgs;
        self.tex2.retain(|&(a, b), &mut bg| {
            if a == id || b == id {
                retired.push(bg);
                false
            } else {
                true
            }
        });
        self.retired_textures.push(old);
    }

    /// 销毁上帧退役的绑定组与纹理（严格子先父后）。
    pub(super) fn flush_retired(&mut self) {
        for bg in self.retired_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
        self.retired_textures.clear();
    }

    pub(super) fn clear(&mut self) {
        for (_, bg) in self.tex1.drain() {
            self.device.destroy_bind_group(bg);
        }
        for (_, bg) in self.tex2.drain() {
            self.device.destroy_bind_group(bg);
        }
        self.flush_retired();
    }
}

/// 计算长度为 `radius + 1`（`radius <= 48`）的对称预归一化 1D 高斯核权重（`w[0] + 2 * sum(w[1..=radius]) == 1`）。
#[cfg(test)]
pub(super) fn compute_gaussian_weights(sigma: f32, radius: i32) -> [f32; 52] {
    let r = radius.clamp(1, 48) as usize;
    let s = f64::from(sigma.max(1e-4));
    let inv_2s2 = -0.5 / (s * s);
    let mut raw = [0.0_f64; 49];
    raw[0] = 1.0;
    let mut sum = 1.0_f64;
    for (k, slot) in raw.iter_mut().enumerate().skip(1).take(r) {
        let kf = k as f64;
        let w = (kf * kf * inv_2s2).exp();
        *slot = w;
        sum += 2.0 * w;
    }
    let inv_sum = 1.0 / sum.max(1e-12);
    let mut packed = [0.0_f32; 52];
    for k in 0..=r {
        packed[k] = (raw[k] * inv_sum) as f32;
    }
    packed
}

/// 硬件双线性配对后的 1D 高斯核（相邻 tap `(2j-1, 2j)` 合并为单次线性采样）。
#[derive(Clone, Copy, Debug)]
pub(super) struct LinearGaussianKernel {
    pub(super) w0: f32,
    pub(super) pair_count: u32,
    pub(super) offsets: [f32; MAX_LINEAR_BLUR_TAPS],
    pub(super) weights: [f32; MAX_LINEAR_BLUR_TAPS],
}

/// 由高精度 `f64` 离散高斯核折叠产出硬件双线性配对偏移与权重。
pub(super) fn compute_gaussian_linear_taps(sigma: f32, radius: i32) -> LinearGaussianKernel {
    let r = radius.clamp(1, 48) as usize;
    let s = f64::from(sigma.max(1e-4));
    let inv_2s2 = -0.5 / (s * s);
    let mut raw = [0.0_f64; 49];
    raw[0] = 1.0;
    let mut sum = 1.0_f64;
    for (k, slot) in raw.iter_mut().enumerate().skip(1).take(r) {
        let kf = k as f64;
        let w = (kf * kf * inv_2s2).exp();
        *slot = w;
        sum += 2.0 * w;
    }
    let inv_sum = 1.0 / sum.max(1e-12);
    let w0 = (raw[0] * inv_sum) as f32;
    let mut offsets = [0.0_f32; MAX_LINEAR_BLUR_TAPS];
    let mut weights = [0.0_f32; MAX_LINEAR_BLUR_TAPS];
    let mut pair_count = 0usize;
    let mut k = 1usize;
    while k <= r && pair_count < MAX_LINEAR_BLUR_TAPS {
        let w1 = raw[k] * inv_sum;
        if k < r {
            let w2 = raw[k + 1] * inv_sum;
            let combined = w1 + w2;
            let frac = if combined > 1e-15 { w2 / combined } else { 0.0 };
            offsets[pair_count] = (k as f64 + frac) as f32;
            weights[pair_count] = combined as f32;
            k += 2;
        } else {
            offsets[pair_count] = k as f32;
            weights[pair_count] = w1 as f32;
            k += 1;
        }
        pair_count += 1;
    }
    LinearGaussianKernel {
        w0,
        pair_count: pair_count as u32,
        offsets,
        weights,
    }
}

/// 单帧单调追加的动态 Uniform 暂存切片（录制阶段追加，提交前一次性上传至 GPU）。
pub(super) struct UniformStaging {
    alignment: u64,
    bytes: Vec<u8>,
}

impl UniformStaging {
    pub(super) fn new(min_align: u32) -> Self {
        Self {
            alignment: u64::from(min_align.max(32)),
            bytes: Vec::with_capacity(4096),
        }
    }

    pub(super) fn clear(&mut self) {
        self.bytes.clear();
    }

    pub(super) fn align_offset(&mut self) -> u32 {
        let cur = self.bytes.len() as u64;
        let aligned = cur.next_multiple_of(self.alignment);
        self.bytes.resize(aligned as usize, 0);
        aligned as u32
    }

    pub(super) fn push_f32(&mut self, v: f32) {
        self.bytes.extend_from_slice(&v.to_le_bytes());
    }

    pub(super) fn push_u32(&mut self, v: u32) {
        self.bytes.extend_from_slice(&v.to_le_bytes());
    }

    pub(super) fn push_vec4(&mut self, v: [f32; 4]) {
        for x in v {
            self.push_f32(x);
        }
    }

    pub(super) fn push_header(
        &mut self,
        dst_slot: AtlasSlot,
        dst_tex_size: (u32, u32),
        src_slot: AtlasSlot,
        extra: [f32; 2],
    ) {
        self.push_vec4([
            dst_slot.x0 as f32,
            dst_slot.y0 as f32,
            dst_slot.x1() as f32,
            dst_slot.y1() as f32,
        ]);
        self.push_vec4([
            1.0 / dst_tex_size.0.max(1) as f32,
            1.0 / dst_tex_size.1.max(1) as f32,
            dst_tex_size.0 as f32,
            dst_tex_size.1 as f32,
        ]);
        self.push_vec4([
            src_slot.x0 as f32,
            src_slot.y0 as f32,
            src_slot.x1() as f32,
            src_slot.y1() as f32,
        ]);
        self.push_vec4([
            (src_slot.x0 as f32) - (dst_slot.x0 as f32),
            (src_slot.y0 as f32) - (dst_slot.y0 as f32),
            extra[0],
            extra[1],
        ]);
    }

    pub(super) fn push_color_chain(
        &mut self,
        dst_slot: AtlasSlot,
        dst_tex_size: (u32, u32),
        src_slot: AtlasSlot,
        ops: &[PackedColorOp],
    ) -> u32 {
        let off = self.align_offset();
        self.push_header(dst_slot, dst_tex_size, src_slot, [0.0, 0.0]);
        let count = ops.len().min(MAX_COLOR_OPS_PER_PASS);
        self.push_u32(count as u32);
        self.push_u32(0);
        self.push_u32(0);
        self.push_u32(0);
        for i in 0..MAX_COLOR_OPS_PER_PASS {
            if let Some(op) = ops.get(i) {
                self.push_vec4(op.row0);
                self.push_vec4(op.row1);
                self.push_vec4(op.row2);
                self.push_vec4([op.alpha_mul, 0.0, 0.0, 0.0]);
            } else {
                for _ in 0..16 {
                    self.push_f32(0.0);
                }
            }
        }
        off
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_blur(
        &mut self,
        dst_slot: AtlasSlot,
        dst_tex_size: (u32, u32),
        src_slot: AtlasSlot,
        dir: (f32, f32),
        sigma: f32,
        radius: i32,
        edge: EdgeMode,
    ) -> u32 {
        let off = self.align_offset();
        let kernel = compute_gaussian_linear_taps(sigma, radius.clamp(1, 48));
        self.push_header(dst_slot, dst_tex_size, src_slot, [0.0, 0.0]);
        self.push_vec4([dir.0, dir.1, kernel.w0, edge.as_f32()]);
        self.push_u32(kernel.pair_count);
        self.push_u32(0);
        self.push_u32(0);
        self.push_u32(0);
        for o in kernel.offsets {
            self.push_f32(o);
        }
        for w in kernel.weights {
            self.push_f32(w);
        }
        off
    }

    pub(super) fn push_scale(
        &mut self,
        dst_slot: AtlasSlot,
        dst_tex_size: (u32, u32),
        src_slot: AtlasSlot,
        edge: EdgeMode,
        downsample_box: bool,
    ) -> u32 {
        let off = self.align_offset();
        self.push_header(dst_slot, dst_tex_size, src_slot, [0.0, 0.0]);
        let sx = (src_slot.width as f32) / (dst_slot.width.max(1) as f32);
        let sy = (src_slot.height as f32) / (dst_slot.height.max(1) as f32);
        self.push_vec4([
            sx,
            sy,
            edge.as_f32(),
            if downsample_box { 1.0 } else { 0.0 },
        ]);
        off
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_drop_shadow(
        &mut self,
        dst_slot: AtlasSlot,
        dst_tex_size: (u32, u32),
        orig_slot: AtlasSlot,
        blurred_slot: AtlasSlot,
        shift: (f32, f32),
        shadow_rgba: [f32; 4],
        edge: EdgeMode,
    ) -> u32 {
        let off = self.align_offset();
        self.push_header(dst_slot, dst_tex_size, orig_slot, [edge.as_f32(), 0.0]);
        self.push_vec4([
            blurred_slot.x0 as f32,
            blurred_slot.y0 as f32,
            blurred_slot.x1() as f32,
            blurred_slot.y1() as f32,
        ]);
        self.push_vec4([
            (blurred_slot.x0 as f32) - (dst_slot.x0 as f32),
            (blurred_slot.y0 as f32) - (dst_slot.y0 as f32),
            shift.0,
            shift.1,
        ]);
        self.push_vec4(shadow_rgba);
        off
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

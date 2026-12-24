//! 统一 WGSL 滤镜后处理管线、动态 Uniform 缓冲与离屏纹理池（`#![forbid(unsafe_code)]`）。
//!
//! 本模块维护 4 条最小化渲染管线（`color_chain`、`blur_1d`、`scale`、`drop_shadow`）与
//! 按需分配、空闲自动回收的离屏纹理池：
//! - 无 CSS `filter` 的常规帧完全不触发管线创建或纹理分配；
//! - 单帧多个同深度滤镜 slot 共享一张动态偏移 Uniform 缓冲与 1 次 `queue.write_buffer` 上传；
//! - 所有浮点/整数均通过 `to_le_bytes` 显式打包，无需 `unsafe` 或额外 `bytemuck` 依赖。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, Buffer, BufferBinding, BufferBindingType,
    BufferDescriptor, BufferUsages, Color, ColorTargetState, ColorWrites, CommandEncoder, Device,
    Extent3d, FragmentState, LoadOp, Operations, PipelineCompilationOptions,
    PipelineLayoutDescriptor, PrimitiveState, PrimitiveTopology, Queue, RenderPassColorAttachment,
    RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, ShaderModuleDescriptor,
    ShaderSource, ShaderStages, StoreOp, TextureDescriptor, TextureDimension, TextureFormat,
    TextureSampleType, TextureUsages, TextureView, TextureViewDescriptor, TextureViewDimension,
    VertexState,
};
use zenui_style::cascade::FilterOp;

use super::filter_graph::{ScheduledPass, TexRole};

/// 单次色彩滤镜 pass 最多合并执行的连续色彩算子个数（与 WGSL `array<ColorOp, 16>` 对齐）。
pub(super) const MAX_COLOR_OPS_PER_PASS: usize = 16;

/// 高斯模糊直接全分辨率分离滤波的标准差阈值；超过时通过 2× 降采样金字塔有界执行。
pub(super) const DIRECT_BLUR_MAX_SIGMA: f32 = 12.0;

/// 连续无滤镜帧数达到该阈值后自动释放离屏池化纹理，归还显存。
const IDLE_RECLAIM_FRAMES: u32 = 60;

/// 高斯模糊、缩放与阴影的边界采样模式（S05 `filter` 用 `Transparent`，S09 `backdrop-filter` 用 `Clamp`）。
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

/// 池化离屏渲染纹理（支持 `RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC | COPY_DST`）。
pub(super) struct PooledTexture {
    pub(super) id: u64,
    pub(super) view: TextureView,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: TextureFormat,
}

impl PooledTexture {
    pub(super) fn create(
        device: &Device,
        format: TextureFormat,
        width: u32,
        height: u32,
        label: &str,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let texture = device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC
                | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        Self {
            id: NEXT_POOLED_TEXTURE_ID.fetch_add(1, Ordering::Relaxed),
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

/// 按池化纹理代际编号缓存的单/双纹理 `BindGroup`，稳态帧零 `create_bind_group` 驱动开销。
#[derive(Default)]
pub(super) struct BindGroupCache {
    tex1: HashMap<u64, BindGroup>,
    tex2: HashMap<(u64, u64), BindGroup>,
}

impl BindGroupCache {
    pub(super) fn ensure_tex1(
        &mut self,
        device: &Device,
        layout: &BindGroupLayout,
        tex: &PooledTexture,
    ) -> u64 {
        let id = tex.id;
        self.tex1.entry(id).or_insert_with(|| {
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("zenui filter tex1 bg"),
                layout,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&tex.view),
                }],
            })
        });
        id
    }

    pub(super) fn ensure_tex2(
        &mut self,
        device: &Device,
        layout: &BindGroupLayout,
        tex0: &PooledTexture,
        tex1: &PooledTexture,
    ) -> (u64, u64) {
        let key = (tex0.id, tex1.id);
        self.tex2.entry(key).or_insert_with(|| {
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("zenui filter tex2 bg"),
                layout,
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(&tex0.view),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::TextureView(&tex1.view),
                    },
                ],
            })
        });
        key
    }

    pub(super) fn get_tex1(&self, id: u64) -> &BindGroup {
        self.tex1.get(&id).expect("tex1 bind group cached")
    }

    pub(super) fn get_tex2(&self, key: (u64, u64)) -> &BindGroup {
        self.tex2.get(&key).expect("tex2 bind group cached")
    }

    pub(super) fn evict(&mut self, id: u64) {
        self.tex1.remove(&id);
        self.tex2.retain(|&(a, b), _| a != id && b != id);
    }

    pub(super) fn clear(&mut self) {
        self.tex1.clear();
        self.tex2.clear();
    }
}

pub(super) const WGSL_COMMON: &str = include_str!("filter.wgsl");

const WGSL_COLOR_ENTRY: &str = r#"
struct ColorOp {
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    alpha_pad: vec4<f32>,
};

struct ColorChainUniform {
    header: SlotHeader,
    op_count: vec4<u32>,
    ops: array<ColorOp, 16>,
};

@group(0) @binding(0)
var<uniform> u_color: ColorChainUniform;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_color.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let off = vec2<i32>(round(u_color.header.params.xy));
    let p = load_texel(src_tex, dst_xy + off, u_color.header.src_rect, 0.0);
    if p.a <= 1e-6 {
        return vec4<f32>(0.0);
    }
    var rgb = clamp(p.rgb / p.a, vec3<f32>(0.0), vec3<f32>(1.0));
    var alpha = clamp(p.a, 0.0, 1.0);
    let count = min(u_color.op_count.x, 16u);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let op = u_color.ops[i];
        let nr = dot(op.row0.xyz, rgb) + op.row0.w;
        let ng = dot(op.row1.xyz, rgb) + op.row1.w;
        let nb = dot(op.row2.xyz, rgb) + op.row2.w;
        rgb = clamp(vec3<f32>(nr, ng, nb), vec3<f32>(0.0), vec3<f32>(1.0));
        alpha = clamp(alpha * op.alpha_pad.x, 0.0, 1.0);
    }
    return vec4<f32>(rgb * alpha, alpha);
}
"#;

const WGSL_BLUR_ENTRY: &str = r#"
struct BlurUniform {
    header: SlotHeader,
    dir_sigma_edge: vec4<f32>,
    radius_pad: vec4<i32>,
    weights: array<vec4<f32>, 13>,
};

@group(0) @binding(0)
var<uniform> u_blur: BlurUniform;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_blur.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let off = vec2<i32>(round(u_blur.header.params.xy));
    let base_xy = dst_xy + off;
    let dir = vec2<i32>(i32(round(u_blur.dir_sigma_edge.x)), i32(round(u_blur.dir_sigma_edge.y)));
    let edge_mode = u_blur.dir_sigma_edge.w;
    let radius = clamp(u_blur.radius_pad.x, 1, 48);

    // 对称预归一化高斯核（CPU 侧以 f64 预计算）：零 GPU exp() 调用，循环减半且免除逐像素除法。
    var acc = load_texel(src_tex, base_xy, u_blur.header.src_rect, edge_mode) * u_blur.weights[0].x;
    for (var k: i32 = 1; k <= radius; k = k + 1) {
        let uk = u32(k);
        let packed = u_blur.weights[uk >> 2u];
        let w = packed[uk & 3u];
        let delta = dir * k;
        let cp = load_texel(src_tex, base_xy + delta, u_blur.header.src_rect, edge_mode);
        let cm = load_texel(src_tex, base_xy - delta, u_blur.header.src_rect, edge_mode);
        acc = acc + (cp + cm) * w;
    }
    return acc;
}
"#;

const WGSL_SCALE_ENTRY: &str = r#"
struct ScaleUniform {
    header: SlotHeader,
    scale_edge_mode: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_scale: ScaleUniform;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_scale.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local_dst = frag_pos.xy - u_scale.header.dst_rect.xy;
    let src_pos = u_scale.header.src_rect.xy + local_dst * u_scale.scale_edge_mode.xy;
    let edge_mode = u_scale.scale_edge_mode.z;
    if u_scale.scale_edge_mode.w > 0.5 {
        let a = sample_bilinear(src_tex, src_pos + vec2<f32>(-0.5, -0.5), u_scale.header.src_rect, edge_mode);
        let b = sample_bilinear(src_tex, src_pos + vec2<f32>(0.5, -0.5), u_scale.header.src_rect, edge_mode);
        let c = sample_bilinear(src_tex, src_pos + vec2<f32>(-0.5, 0.5), u_scale.header.src_rect, edge_mode);
        let d = sample_bilinear(src_tex, src_pos + vec2<f32>(0.5, 0.5), u_scale.header.src_rect, edge_mode);
        return (a + b + c + d) * 0.25;
    }
    return sample_bilinear(src_tex, src_pos, u_scale.header.src_rect, edge_mode);
}
"#;

const WGSL_SHADOW_ENTRY: &str = r#"
struct DropShadowUniform {
    header: SlotHeader,
    blurred_rect: vec4<f32>,
    blurred_offset_shift: vec4<f32>,
    shadow_color: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_shadow: DropShadowUniform;

@group(1) @binding(0)
var orig_tex: texture_2d<f32>;

@group(1) @binding(1)
var blurred_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_shadow.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let orig_off = vec2<i32>(round(u_shadow.header.params.xy));
    let edge_mode = u_shadow.header.params.z;
    let orig = load_texel(orig_tex, dst_xy + orig_off, u_shadow.header.src_rect, edge_mode);

    let blur_pos = frag_pos.xy + u_shadow.blurred_offset_shift.xy - u_shadow.blurred_offset_shift.zw;
    let blurred = sample_bilinear(blurred_tex, blur_pos, u_shadow.blurred_rect, edge_mode);
    let sa = clamp(blurred.a * u_shadow.shadow_color.a, 0.0, 1.0);
    let shadow = vec4<f32>(u_shadow.shadow_color.rgb * sa, sa);
    return orig + shadow * (1.0 - orig.a);
}
"#;

/// Uniform 字节大小（各管线动态绑定最小可见窗口大小）。
const COLOR_UNIFORM_SIZE: u64 = 1104;
const BLUR_UNIFORM_SIZE: u64 = 304;
const SCALE_UNIFORM_SIZE: u64 = 80;
const SHADOW_UNIFORM_SIZE: u64 = 112;

/// 计算长度为 `radius + 1`（`radius <= 48`）的对称预归一化 1D 高斯核权重（`w[0] + 2 * sum(w[1..=radius]) == 1`）。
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

/// 单深度批次内的动态 Uniform 暂存切片（录制阶段追加，提交前一次性上传至 GPU）。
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

    fn push_i32(&mut self, v: i32) {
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
        let clamped_radius = radius.clamp(1, 48);
        self.push_header(dst_slot, dst_tex_size, src_slot, [0.0, 0.0]);
        self.push_vec4([dir.0, dir.1, sigma, edge.as_f32()]);
        self.push_i32(clamped_radius);
        self.push_i32(0);
        self.push_i32(0);
        self.push_i32(0);
        let weights = compute_gaussian_weights(sigma, clamped_radius);
        for w in weights {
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

/// 渲染器持有的懒初始化 WGSL 滤镜管线与纹理池状态。
pub(super) struct FilterPipelines {
    format: TextureFormat,
    uniform_bgl_color: BindGroupLayout,
    uniform_bgl_blur: BindGroupLayout,
    uniform_bgl_scale: BindGroupLayout,
    uniform_bgl_shadow: BindGroupLayout,
    pub(super) tex1_bgl: BindGroupLayout,
    pub(super) tex2_bgl: BindGroupLayout,
    color_pipeline: RenderPipeline,
    blur_pipeline: RenderPipeline,
    scale_pipeline: RenderPipeline,
    shadow_pipeline: RenderPipeline,
    uniform_buffer: Buffer,
    uniform_capacity: u64,
    uniform_bg_color: BindGroup,
    uniform_bg_blur: BindGroup,
    uniform_bg_scale: BindGroup,
    uniform_bg_shadow: BindGroup,
    pub(super) bg_cache: BindGroupCache,
    pub(super) staging: UniformStaging,
    pub(super) scratch_a: Option<PooledTexture>,
    pub(super) scratch_b: Option<PooledTexture>,
    pub(super) scratch_c: Option<PooledTexture>,
    pub(super) level_outputs: Vec<PooledTexture>,
    pub(super) s09: super::mask_pipeline::S09Pipelines,
    /// 跨帧复用的离屏滤波/蒙版/背景编码缓冲，避免每张图集页新建 `vello_gpu::Scene`。
    pub(super) offscreen_scene: vello_gpu::Scene,
    idle_frames: u32,
    recent_peak_outputs: usize,
    output_trim_frames: u32,
}

impl FilterPipelines {
    pub(super) fn new(device: &Device, format: TextureFormat) -> Self {
        let make_uniform_bgl = |label: &str, min_size: u64| {
            device.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX_FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(min_size),
                    },
                    count: None,
                }],
            })
        };
        let uniform_bgl_color = make_uniform_bgl("zenui filter color ubo bgl", COLOR_UNIFORM_SIZE);
        let uniform_bgl_blur = make_uniform_bgl("zenui filter blur ubo bgl", BLUR_UNIFORM_SIZE);
        let uniform_bgl_scale = make_uniform_bgl("zenui filter scale ubo bgl", SCALE_UNIFORM_SIZE);
        let uniform_bgl_shadow =
            make_uniform_bgl("zenui filter shadow ubo bgl", SHADOW_UNIFORM_SIZE);

        let tex_entry = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: false },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let tex1_bgl = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("zenui filter tex1 bgl"),
            entries: &[tex_entry(0)],
        });
        let tex2_bgl = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("zenui filter tex2 bgl"),
            entries: &[tex_entry(0), tex_entry(1)],
        });

        let make_pipeline =
            |label: &str, entry_wgsl: &str, u_bgl: &BindGroupLayout, t_bgl: &BindGroupLayout| {
                let source = format!("{WGSL_COMMON}\n{entry_wgsl}");
                let module = device.create_shader_module(ShaderModuleDescriptor {
                    label: Some(label),
                    source: ShaderSource::Wgsl(source.into()),
                });
                let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[Some(u_bgl), Some(t_bgl)],
                    immediate_size: 0,
                });
                device.create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: VertexState {
                        module: &module,
                        entry_point: Some("vs_main"),
                        buffers: &[],
                        compilation_options: PipelineCompilationOptions::default(),
                    },
                    fragment: Some(FragmentState {
                        module: &module,
                        entry_point: Some("fs_main"),
                        targets: &[Some(ColorTargetState {
                            format,
                            blend: None,
                            write_mask: ColorWrites::ALL,
                        })],
                        compilation_options: PipelineCompilationOptions::default(),
                    }),
                    primitive: PrimitiveState {
                        topology: PrimitiveTopology::TriangleStrip,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };

        let color_pipeline = make_pipeline(
            "zenui filter color pipeline",
            WGSL_COLOR_ENTRY,
            &uniform_bgl_color,
            &tex1_bgl,
        );
        let blur_pipeline = make_pipeline(
            "zenui filter blur pipeline",
            WGSL_BLUR_ENTRY,
            &uniform_bgl_blur,
            &tex1_bgl,
        );
        let scale_pipeline = make_pipeline(
            "zenui filter scale pipeline",
            WGSL_SCALE_ENTRY,
            &uniform_bgl_scale,
            &tex1_bgl,
        );
        let shadow_pipeline = make_pipeline(
            "zenui filter drop-shadow pipeline",
            WGSL_SHADOW_ENTRY,
            &uniform_bgl_shadow,
            &tex2_bgl,
        );

        let initial_cap = 16_384_u64;
        let uniform_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("zenui filter dynamic uniform buffer"),
            size: initial_cap,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (uniform_bg_color, uniform_bg_blur, uniform_bg_scale, uniform_bg_shadow) =
            Self::create_uniform_bind_groups(
                device,
                &uniform_buffer,
                &uniform_bgl_color,
                &uniform_bgl_blur,
                &uniform_bgl_scale,
                &uniform_bgl_shadow,
            );

        let s09 = super::mask_pipeline::S09Pipelines::new(
            device,
            format,
            &uniform_buffer,
            &tex1_bgl,
            &tex2_bgl,
        );

        let min_align = device.limits().min_uniform_buffer_offset_alignment;
        Self {
            format,
            uniform_bgl_color,
            uniform_bgl_blur,
            uniform_bgl_scale,
            uniform_bgl_shadow,
            tex1_bgl,
            tex2_bgl,
            color_pipeline,
            blur_pipeline,
            scale_pipeline,
            shadow_pipeline,
            uniform_buffer,
            uniform_capacity: initial_cap,
            uniform_bg_color,
            uniform_bg_blur,
            uniform_bg_scale,
            uniform_bg_shadow,
            bg_cache: BindGroupCache::default(),
            staging: UniformStaging::new(min_align),
            scratch_a: None,
            scratch_b: None,
            scratch_c: None,
            level_outputs: Vec::new(),
            s09,
            offscreen_scene: vello_gpu::Scene::new(1, 1),
            idle_frames: 0,
            recent_peak_outputs: 0,
            output_trim_frames: 0,
        }
    }

    fn create_uniform_bind_groups(
        device: &Device,
        buffer: &Buffer,
        bgl_color: &BindGroupLayout,
        bgl_blur: &BindGroupLayout,
        bgl_scale: &BindGroupLayout,
        bgl_shadow: &BindGroupLayout,
    ) -> (BindGroup, BindGroup, BindGroup, BindGroup) {
        let make = |label: &str, layout: &BindGroupLayout, size: u64| {
            device.create_bind_group(&BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size),
                    }),
                }],
            })
        };
        (
            make("zenui filter color ubo bg", bgl_color, COLOR_UNIFORM_SIZE),
            make("zenui filter blur ubo bg", bgl_blur, BLUR_UNIFORM_SIZE),
            make("zenui filter scale ubo bg", bgl_scale, SCALE_UNIFORM_SIZE),
            make(
                "zenui filter shadow ubo bg",
                bgl_shadow,
                SHADOW_UNIFORM_SIZE,
            ),
        )
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    /// 常规无滤镜帧记账：连续空闲达到阈值后释放池化纹理，避免长期占用显存。
    pub(super) fn note_idle_frame(&mut self) {
        self.idle_frames = self.idle_frames.saturating_add(1);
        if self.idle_frames >= IDLE_RECLAIM_FRAMES {
            self.release_textures();
        }
    }

    /// 本帧存在活跃滤镜时重置空闲计数。
    pub(super) fn note_active_frame(&mut self) {
        self.idle_frames = 0;
    }

    /// 活跃滤镜帧结束后对尾部闲置多页输出纹理执行冷却裁切，避免瞬时深层嵌套尖峰长期占住显存。
    pub(super) fn note_used_level_outputs(&mut self, used_count: usize) {
        if used_count < self.level_outputs.len() {
            self.recent_peak_outputs = self.recent_peak_outputs.max(used_count);
            self.output_trim_frames = self.output_trim_frames.saturating_add(1);
            if self.output_trim_frames >= IDLE_RECLAIM_FRAMES {
                for dropped in self.level_outputs.drain(self.recent_peak_outputs..) {
                    self.bg_cache.evict(dropped.id);
                }
                self.recent_peak_outputs = 0;
                self.output_trim_frames = 0;
            }
        } else {
            self.recent_peak_outputs = 0;
            self.output_trim_frames = 0;
        }
    }

    /// 释放全部池化离屏纹理（保留已编译的 wgpu 管线）。
    pub(super) fn release_textures(&mut self) {
        self.scratch_a = None;
        self.scratch_b = None;
        self.scratch_c = None;
        self.level_outputs.clear();
        self.s09.release_textures();
        self.bg_cache.clear();
        self.idle_frames = 0;
        self.recent_peak_outputs = 0;
        self.output_trim_frames = 0;
    }

    /// 将内部复用 `staging` 缓冲一次性上传至 GPU 动态 Uniform 缓冲。
    pub(super) fn upload_staged_uniforms(&mut self, device: &Device, queue: &Queue) {
        if self.staging.as_bytes().is_empty() {
            return;
        }
        let needed = (self.staging.as_bytes().len() as u64).saturating_add(COLOR_UNIFORM_SIZE);
        if needed > self.uniform_capacity {
            let new_cap = needed.next_power_of_two().max(16_384);
            self.uniform_buffer = device.create_buffer(&BufferDescriptor {
                label: Some("zenui filter dynamic uniform buffer"),
                size: new_cap,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.uniform_capacity = new_cap;
            let (bg_c, bg_b, bg_s, bg_d) = Self::create_uniform_bind_groups(
                device,
                &self.uniform_buffer,
                &self.uniform_bgl_color,
                &self.uniform_bgl_blur,
                &self.uniform_bgl_scale,
                &self.uniform_bgl_shadow,
            );
            self.uniform_bg_color = bg_c;
            self.uniform_bg_blur = bg_b;
            self.uniform_bg_scale = bg_s;
            self.uniform_bg_shadow = bg_d;
            self.s09.rebind_uniform_buffer(device, &self.uniform_buffer);
        }
        queue.write_buffer(&self.uniform_buffer, 0, self.staging.as_bytes());
    }

    pub(super) fn ensure_scratch_a(&mut self, device: &Device, w: u32, h: u32) {
        let reuse = self
            .scratch_a
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.scratch_a.take() {
                self.bg_cache.evict(old.id);
            }
            self.scratch_a = Some(PooledTexture::create(
                device,
                self.format,
                w,
                h,
                "zenui filter scratch A",
            ));
        }
    }

    pub(super) fn ensure_scratch_b(&mut self, device: &Device, w: u32, h: u32) {
        let reuse = self
            .scratch_b
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.scratch_b.take() {
                self.bg_cache.evict(old.id);
            }
            self.scratch_b = Some(PooledTexture::create(
                device,
                self.format,
                w,
                h,
                "zenui filter scratch B",
            ));
        }
    }

    pub(super) fn ensure_scratch_c(&mut self, device: &Device, w: u32, h: u32) {
        let reuse = self
            .scratch_c
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.scratch_c.take() {
                self.bg_cache.evict(old.id);
            }
            self.scratch_c = Some(PooledTexture::create(
                device,
                self.format,
                w,
                h,
                "zenui filter scratch C",
            ));
        }
    }

    pub(super) fn ensure_level_output(&mut self, device: &Device, index: usize, w: u32, h: u32) {
        if index < self.level_outputs.len() {
            if !self.level_outputs[index].matches_at_least(self.format, w, h) {
                let old_id = self.level_outputs[index].id;
                self.bg_cache.evict(old_id);
                self.level_outputs[index] =
                    PooledTexture::create(device, self.format, w, h, "zenui filter level output");
            }
        } else {
            while self.level_outputs.len() <= index {
                self.level_outputs.push(PooledTexture::create(
                    device,
                    self.format,
                    w,
                    h,
                    "zenui filter level output",
                ));
            }
        }
    }

    /// 合并执行已调度的滤镜 pass 序列：相邻共享相同 `dst` 的安全 pass 共用单次 `RenderPass`，
    /// 并从 `bg_cache` 零分配复用纹理绑定组，仅在管线或绑定组切换时发出状态变更。
    pub(super) fn encode_scheduled_passes(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        passes: &[ScheduledPass],
        use_backdrop_output: bool,
        output_page_idx: usize,
        cleared_output: &mut bool,
    ) {
        if passes.is_empty() {
            return;
        }
        // 1. 先预热全部涉及的池化纹理 BindGroup，避免 RenderPass 录制期间发生可变借用冲突。
        let output_tex = if use_backdrop_output {
            &self.s09.backdrop_outputs[output_page_idx]
        } else {
            &self.level_outputs[output_page_idx]
        };
        fn resolve_tex<'a>(
            role: TexRole,
            scratch_a: &'a Option<PooledTexture>,
            scratch_b: &'a Option<PooledTexture>,
            scratch_c: &'a Option<PooledTexture>,
            output_tex: &'a PooledTexture,
        ) -> &'a PooledTexture {
            match role {
                TexRole::ScratchA => scratch_a.as_ref().expect("scratch A"),
                TexRole::ScratchB => scratch_b.as_ref().expect("scratch B"),
                TexRole::ScratchC => scratch_c.as_ref().expect("scratch C"),
                TexRole::LevelOutput => output_tex,
            }
        }
        for pass in passes {
            let t0 = resolve_tex(
                pass.src0,
                &self.scratch_a,
                &self.scratch_b,
                &self.scratch_c,
                output_tex,
            );
            if let Some(src1) = pass.src1 {
                let t1 = resolve_tex(
                    src1,
                    &self.scratch_a,
                    &self.scratch_b,
                    &self.scratch_c,
                    output_tex,
                );
                self.bg_cache.ensure_tex2(device, &self.tex2_bgl, t0, t1);
            } else {
                self.bg_cache.ensure_tex1(device, &self.tex1_bgl, t0);
            }
        }

        // 2. 按连续同目标 `dst` 合并开启单次 `RenderPass`。
        let mut idx = 0usize;
        while idx < passes.len() {
            let first = &passes[idx];
            let run_dst = first.dst;
            debug_assert!(
                first.src0 != run_dst && first.src1 != Some(run_dst),
                "filter scheduler must never emit a self-aliasing pass"
            );
            if first.src0 == run_dst || first.src1 == Some(run_dst) {
                idx += 1;
                continue;
            }
            let clear_first = run_dst == TexRole::LevelOutput && !*cleared_output;
            if clear_first {
                *cleared_output = true;
            }
            let dst_view = &resolve_tex(
                run_dst,
                &self.scratch_a,
                &self.scratch_b,
                &self.scratch_c,
                output_tex,
            )
            .view;
            let load = if clear_first {
                LoadOp::Clear(Color::TRANSPARENT)
            } else {
                LoadOp::Load
            };
            let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui filter coalesced pass"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: dst_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load,
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut bound_kind: Option<FilterPassKind> = None;
            let mut bound_tex: Option<(u64, Option<u64>)> = None;
            while idx < passes.len() {
                let pass = &passes[idx];
                if pass.dst != run_dst || pass.src0 == run_dst || pass.src1 == Some(run_dst) {
                    break;
                }
                let (pipeline, u_bg) = match pass.kind {
                    FilterPassKind::Color => (&self.color_pipeline, &self.uniform_bg_color),
                    FilterPassKind::Blur => (&self.blur_pipeline, &self.uniform_bg_blur),
                    FilterPassKind::Scale => (&self.scale_pipeline, &self.uniform_bg_scale),
                    FilterPassKind::DropShadow => (&self.shadow_pipeline, &self.uniform_bg_shadow),
                };
                if bound_kind != Some(pass.kind) {
                    rp.set_pipeline(pipeline);
                    bound_kind = Some(pass.kind);
                }
                rp.set_bind_group(0, u_bg, &[pass.uniform_offset]);
                let id0 = resolve_tex(
                    pass.src0,
                    &self.scratch_a,
                    &self.scratch_b,
                    &self.scratch_c,
                    output_tex,
                )
                .id;
                let tex_key = (
                    id0,
                    pass.src1.map(|s1| {
                        resolve_tex(
                            s1,
                            &self.scratch_a,
                            &self.scratch_b,
                            &self.scratch_c,
                            output_tex,
                        )
                        .id
                    }),
                );
                if bound_tex != Some(tex_key) {
                    let bg = match tex_key.1 {
                        Some(id1) => self.bg_cache.get_tex2((id0, id1)),
                        None => self.bg_cache.get_tex1(id0),
                    };
                    rp.set_bind_group(1, bg, &[]);
                    bound_tex = Some(tex_key);
                }
                rp.draw(0..4, 0..1);
                idx += 1;
            }
        }
    }
}

/// WGSL 滤镜管线种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FilterPassKind {
    Color,
    Blur,
    Scale,
    DropShadow,
}

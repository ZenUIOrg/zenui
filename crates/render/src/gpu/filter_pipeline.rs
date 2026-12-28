//! 统一 WGSL 滤镜后处理管线、动态 Uniform 缓冲与离屏纹理池（`#![forbid(unsafe_code)]`）。
//!
//! 本模块经 [`zenui_gpu::RenderDevice`] 与 [`zenui_gpu::CommandRecorder`] 维护 4 条最小化渲染管线
//! （`color_chain`、`blur_1d`、`scale`、`drop_shadow`）与按需分配、空闲自动回收的离屏瞬态纹理池：
//! - 模糊、缩放与阴影管线统一采用槽位安全硬件双线性采样（`blur_1d` 通过相邻权重配对将采样数减半，
//!   并在 `DIRECT_BLUR_MAX_SIGMA = 4.0` 之上走 2× 降采样金字塔）；
//! - 每张图集页首次写入 `ScratchB`、`ScratchC` 与 `LevelOutput` 时均执行 `LoadOp::Clear(TRANSPARENT)`，
//!   杜绝跨帧脏 gutter 渗入；
//! - 所有池化纹理与绑定组在驱逐、空闲回收及 `Drop` 时显式归还设备，零句柄表泄漏。

use zenui_gpu::{
    AddressMode, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, BindingSlotKind, BlendMode, BufferDescriptor, BufferId, BufferUsages,
    ClearColor, ColorAttachment, ColorTargetState, ColorWrites, CommandRecorder, FilterMode,
    LoadOp, PrimitiveTopology, RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor,
    RenderPipelineId, SamplerDescriptor, SamplerId, ShaderModuleDescriptor, ShaderSourcePayload,
    ShaderStageFlags, StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, TargetOpacityClass,
    TextureFormat, TransientResourceRole,
};

use super::filter_graph::{ScheduledPass, TexRole};
pub(super) use super::filter_resources::{
    AtlasSlot, BindGroupCache, DIRECT_BLUR_MAX_SIGMA, EdgeMode, MAX_COLOR_OPS_PER_PASS,
    PackedColorOp, PooledTexture, UniformStaging,
};
#[cfg(test)]
pub(super) use super::filter_resources::{compute_gaussian_linear_taps, compute_gaussian_weights};
use super::wgpu_backend::WgpuDevice;

/// 连续无滤镜帧数达到该阈值后自动释放离屏池化纹理，归还显存。
const IDLE_RECLAIM_FRAMES: u32 = 60;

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

pub(super) const WGSL_BLUR_ENTRY: &str = r#"
struct BlurUniform {
    header: SlotHeader,
    // `[dir_x, dir_y, w0, edge_mode]`
    dir_w0_edge: vec4<f32>,
    // `[pair_count, 0, 0, 0]`
    pair_count_pad: vec4<u32>,
    // 最多 24 个线性配对偏移（覆盖离散半径 <= 48）
    offsets: array<vec4<f32>, 6>,
    // 对应 24 个配对权重（满足 w0 + 2 * sum(weights) == 1）
    weights: array<vec4<f32>, 6>,
};

@group(0) @binding(0)
var<uniform> u_blur: BlurUniform;

@group(0) @binding(1)
var lin_sampler: sampler;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_blur.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let base_pos = frag_pos.xy + u_blur.header.params.xy;
    let dir = u_blur.dir_w0_edge.xy;
    let w0 = u_blur.dir_w0_edge.z;
    let edge_mode = u_blur.dir_w0_edge.w;
    let pair_count = min(u_blur.pair_count_pad.x, 24u);

    // 对称线性配对硬件双线性高斯核（CPU 侧以 f64 预计算）：采样次数近减半，边界由槽位安全夹紧与脚印遮罩保证零串槽。
    var acc = load_texel(src_tex, vec2<i32>(floor(base_pos)), u_blur.header.src_rect, edge_mode) * w0;
    for (var j: u32 = 0u; j < pair_count; j = j + 1u) {
        let vec_idx = j >> 2u;
        let lane = j & 3u;
        let off = u_blur.offsets[vec_idx][lane];
        let w = u_blur.weights[vec_idx][lane];
        let delta = dir * off;
        let cp = sample_bilinear(src_tex, lin_sampler, base_pos + delta, u_blur.header.src_rect, edge_mode);
        let cm = sample_bilinear(src_tex, lin_sampler, base_pos - delta, u_blur.header.src_rect, edge_mode);
        acc = acc + (cp + cm) * w;
    }
    return acc;
}
"#;

pub(super) const WGSL_SCALE_ENTRY: &str = r#"
struct ScaleUniform {
    header: SlotHeader,
    scale_edge_mode: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_scale: ScaleUniform;

@group(0) @binding(1)
var lin_sampler: sampler;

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
        let a = sample_bilinear(src_tex, lin_sampler, src_pos + vec2<f32>(-0.5, -0.5), u_scale.header.src_rect, edge_mode);
        let b = sample_bilinear(src_tex, lin_sampler, src_pos + vec2<f32>(0.5, -0.5), u_scale.header.src_rect, edge_mode);
        let c = sample_bilinear(src_tex, lin_sampler, src_pos + vec2<f32>(-0.5, 0.5), u_scale.header.src_rect, edge_mode);
        let d = sample_bilinear(src_tex, lin_sampler, src_pos + vec2<f32>(0.5, 0.5), u_scale.header.src_rect, edge_mode);
        return (a + b + c + d) * 0.25;
    }
    return sample_bilinear(src_tex, lin_sampler, src_pos, u_scale.header.src_rect, edge_mode);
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

@group(0) @binding(1)
var lin_sampler: sampler;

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
    let blurred = sample_bilinear(blurred_tex, lin_sampler, blur_pos, u_shadow.blurred_rect, edge_mode);
    let sa = clamp(blurred.a * u_shadow.shadow_color.a, 0.0, 1.0);
    let shadow = vec4<f32>(u_shadow.shadow_color.rgb * sa, sa);
    return orig + shadow * (1.0 - orig.a);
}
"#;

/// Uniform 字节大小（各管线动态绑定最小可见窗口大小）。
const COLOR_UNIFORM_SIZE: u64 = 1104;
const BLUR_UNIFORM_SIZE: u64 = 288;
const SCALE_UNIFORM_SIZE: u64 = 80;
const SHADOW_UNIFORM_SIZE: u64 = 112;

/// 渲染器持有的懒初始化 WGSL 滤镜管线与瞬态纹理池状态。
pub(super) struct FilterPipelines {
    device: WgpuDevice,
    format: TextureFormat,
    linear_sampler: SamplerId,
    uniform_bgl_color: BindSlotLayoutId,
    uniform_bgl_blur: BindSlotLayoutId,
    uniform_bgl_scale: BindSlotLayoutId,
    uniform_bgl_shadow: BindSlotLayoutId,
    pub(super) tex1_bgl: BindSlotLayoutId,
    pub(super) tex2_bgl: BindSlotLayoutId,
    color_pipeline: RenderPipelineId,
    blur_pipeline: RenderPipelineId,
    scale_pipeline: RenderPipelineId,
    shadow_pipeline: RenderPipelineId,
    uniform_buffer: BufferId,
    uniform_capacity: u64,
    uniform_align: u64,
    uniform_bg_color: BindGroupId,
    uniform_bg_blur: BindGroupId,
    uniform_bg_scale: BindGroupId,
    uniform_bg_shadow: BindGroupId,
    retired_uniform_chunks: Vec<(BufferId, [BindGroupId; 7])>,
    frame_total_uniform_bytes: u64,
    last_frame_uniform_bytes: u64,
    pub(super) bg_cache: BindGroupCache,
    pub(super) staging: UniformStaging,
    pub(super) scratch_a: Option<PooledTexture>,
    pub(super) scratch_b: Option<PooledTexture>,
    pub(super) scratch_c: Option<PooledTexture>,
    pub(super) level_outputs: Vec<PooledTexture>,
    pub(super) s09: super::mask_pipeline::S09Pipelines,
    idle_frames: u32,
    recent_peak_outputs: usize,
    output_trim_frames: u32,
}

impl Drop for FilterPipelines {
    fn drop(&mut self) {
        // 严格遵守子先父后析构顺序：先清绑定组缓存与池化纹理、再销毁退役 UBO 块与 `s09`，
        // 最后销毁共享 `uniform_buffer`、`linear_sampler` 与布局。
        self.release_textures();
        self.destroy_retired_uniform_chunks();
        self.s09.destroy_gpu_resources();
        for p in [
            self.color_pipeline,
            self.blur_pipeline,
            self.scale_pipeline,
            self.shadow_pipeline,
        ] {
            self.device.destroy_render_pipeline(p);
        }
        for bg in [
            self.uniform_bg_color,
            self.uniform_bg_blur,
            self.uniform_bg_scale,
            self.uniform_bg_shadow,
        ] {
            self.device.destroy_bind_group(bg);
        }
        self.device.destroy_buffer(self.uniform_buffer);
        self.device.destroy_sampler(self.linear_sampler);
        for bgl in [
            self.uniform_bgl_color,
            self.uniform_bgl_blur,
            self.uniform_bgl_scale,
            self.uniform_bgl_shadow,
            self.tex1_bgl,
            self.tex2_bgl,
        ] {
            self.device.destroy_bind_slot_layout(bgl);
        }
    }
}

impl FilterPipelines {
    pub(super) fn new(device: &WgpuDevice, format: TextureFormat) -> Self {
        let linear_sampler = device
            .create_sampler(&SamplerDescriptor {
                label: Some("zenui filter linear sampler"),
                address_mode_u: AddressMode::ClampToEdge,
                address_mode_v: AddressMode::ClampToEdge,
                address_mode_w: AddressMode::ClampToEdge,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: FilterMode::Nearest,
            })
            .expect("filter linear sampler");

        let make_uniform_only_bgl = |label: &str, min_size: u64| {
            device
                .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                    label: Some(label),
                    entries: &[StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                        kind: BindingSlotKind::UniformBuffer {
                            dynamic_offset: true,
                            min_size,
                        },
                    }],
                })
                .expect("filter uniform bgl")
        };
        let make_uniform_sampler_bgl = |label: &str, min_size: u64| {
            device
                .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                    label: Some(label),
                    entries: &[
                        StaticBindSlotEntry {
                            binding: 0,
                            visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                            kind: BindingSlotKind::UniformBuffer {
                                dynamic_offset: true,
                                min_size,
                            },
                        },
                        StaticBindSlotEntry {
                            binding: 1,
                            visibility: ShaderStageFlags::FRAGMENT,
                            kind: BindingSlotKind::Sampler,
                        },
                    ],
                })
                .expect("filter uniform+sampler bgl")
        };

        let uniform_bgl_color =
            make_uniform_only_bgl("zenui filter color ubo bgl", COLOR_UNIFORM_SIZE);
        let uniform_bgl_blur =
            make_uniform_sampler_bgl("zenui filter blur ubo bgl", BLUR_UNIFORM_SIZE);
        let uniform_bgl_scale =
            make_uniform_sampler_bgl("zenui filter scale ubo bgl", SCALE_UNIFORM_SIZE);
        let uniform_bgl_shadow =
            make_uniform_sampler_bgl("zenui filter shadow ubo bgl", SHADOW_UNIFORM_SIZE);

        let tex1_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui filter tex1 bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: true },
                }],
            })
            .expect("filter tex1 bgl");
        let tex2_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui filter tex2 bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: true },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: true },
                    },
                ],
            })
            .expect("filter tex2 bgl");

        let make_pipeline =
            |label: &str, entry_wgsl: &str, u_bgl: BindSlotLayoutId, t_bgl: BindSlotLayoutId| {
                let source = format!("{WGSL_COMMON}\n{entry_wgsl}");
                device
                    .create_render_pipeline(&RenderPipelineDescriptor {
                        label: Some(label),
                        bind_slot_layouts: &[u_bgl, t_bgl],
                        root_constants_bytes: 0,
                        shader: ShaderModuleDescriptor {
                            label: Some(label),
                            source: ShaderSourcePayload::Wgsl(&source),
                            vertex_entry: Some("vs_main"),
                            fragment_entry: Some("fs_main"),
                            compute_entry: None,
                            sha256: None,
                        },
                        vertex_buffers: &[],
                        topology: PrimitiveTopology::TriangleStrip,
                        color_targets: &[ColorTargetState {
                            format,
                            blend: BlendMode::Replace,
                            write_mask: ColorWrites::ALL,
                        }],
                        depth_stencil: None,
                    })
                    .expect("filter render pipeline")
            };

        let color_pipeline = make_pipeline(
            "zenui filter color pipeline",
            WGSL_COLOR_ENTRY,
            uniform_bgl_color,
            tex1_bgl,
        );
        let blur_pipeline = make_pipeline(
            "zenui filter blur pipeline",
            WGSL_BLUR_ENTRY,
            uniform_bgl_blur,
            tex1_bgl,
        );
        let scale_pipeline = make_pipeline(
            "zenui filter scale pipeline",
            WGSL_SCALE_ENTRY,
            uniform_bgl_scale,
            tex1_bgl,
        );
        let shadow_pipeline = make_pipeline(
            "zenui filter drop-shadow pipeline",
            WGSL_SHADOW_ENTRY,
            uniform_bgl_shadow,
            tex2_bgl,
        );

        let initial_cap = 16_384_u64;
        let uniform_buffer = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui filter dynamic uniform buffer"),
                size: initial_cap,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("filter uniform buffer");
        let (uniform_bg_color, uniform_bg_blur, uniform_bg_scale, uniform_bg_shadow) =
            Self::create_uniform_bind_groups(
                device,
                uniform_buffer,
                linear_sampler,
                uniform_bgl_color,
                uniform_bgl_blur,
                uniform_bgl_scale,
                uniform_bgl_shadow,
            );

        let s09 = super::mask_pipeline::S09Pipelines::new(
            device,
            format,
            uniform_buffer,
            linear_sampler,
            tex1_bgl,
            tex2_bgl,
        );

        let min_align = device.capabilities().min_uniform_buffer_offset_alignment;
        Self {
            device: device.clone(),
            format,
            linear_sampler,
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
            uniform_align: u64::from(min_align.max(256)),
            uniform_bg_color,
            uniform_bg_blur,
            uniform_bg_scale,
            uniform_bg_shadow,
            retired_uniform_chunks: Vec::new(),
            frame_total_uniform_bytes: 0,
            last_frame_uniform_bytes: 0,
            bg_cache: BindGroupCache::new(device),
            staging: UniformStaging::new(min_align),
            scratch_a: None,
            scratch_b: None,
            scratch_c: None,
            level_outputs: Vec::new(),
            s09,
            idle_frames: 0,
            recent_peak_outputs: 0,
            output_trim_frames: 0,
        }
    }

    fn create_uniform_bind_groups(
        device: &WgpuDevice,
        buffer: BufferId,
        linear_sampler: SamplerId,
        bgl_color: BindSlotLayoutId,
        bgl_blur: BindSlotLayoutId,
        bgl_scale: BindSlotLayoutId,
        bgl_shadow: BindSlotLayoutId,
    ) -> (BindGroupId, BindGroupId, BindGroupId, BindGroupId) {
        let bg_color = device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui filter color ubo bg"),
                layout: bgl_color,
                entries: &[BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer,
                        offset: 0,
                        size: Some(COLOR_UNIFORM_SIZE),
                    },
                }],
            })
            .expect("filter color bg");
        let make_sampled = |label: &str, layout: BindSlotLayoutId, size: u64| {
            device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some(label),
                    layout,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::Buffer {
                                buffer,
                                offset: 0,
                                size: Some(size),
                            },
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::Sampler(linear_sampler),
                        },
                    ],
                })
                .expect("filter sampled ubo bg")
        };
        (
            bg_color,
            make_sampled("zenui filter blur ubo bg", bgl_blur, BLUR_UNIFORM_SIZE),
            make_sampled("zenui filter scale ubo bg", bgl_scale, SCALE_UNIFORM_SIZE),
            make_sampled(
                "zenui filter shadow ubo bg",
                bgl_shadow,
                SHADOW_UNIFORM_SIZE,
            ),
        )
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    /// 常规无滤镜帧记账：立即回收上帧退役块/纹理，连续空闲达到阈值后释放池化纹理，避免长期占用显存。
    pub(super) fn note_idle_frame(&mut self) {
        self.destroy_retired_uniform_chunks();
        self.bg_cache.flush_retired();
        self.staging.clear();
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

    /// 释放全部池化离屏纹理（保留已编译的管线对象）。
    pub(super) fn release_textures(&mut self) {
        // 先销毁引用池化纹理视图的绑定组，再释放底层纹理与视图，保证严格子先父后顺序。
        self.bg_cache.clear();
        self.scratch_a = None;
        self.scratch_b = None;
        self.scratch_c = None;
        self.level_outputs.clear();
        self.s09.release_textures();
        self.idle_frames = 0;
        self.recent_peak_outputs = 0;
        self.output_trim_frames = 0;
    }

    fn destroy_retired_uniform_chunks(&mut self) {
        for (buf, bgs) in self.retired_uniform_chunks.drain(..) {
            for bg in bgs {
                self.device.destroy_bind_group(bg);
            }
            self.device.destroy_buffer(buf);
        }
    }

    /// 单帧开始：释放上帧退役 UBO/纹理，仅清空一次 `staging`，并按上帧峰值在录制任何 Pass 前预扩容主缓冲。
    pub(super) fn begin_frame(&mut self) {
        self.destroy_retired_uniform_chunks();
        self.bg_cache.flush_retired();
        self.staging.clear();
        self.frame_total_uniform_bytes = 0;
        let pre_need = self
            .last_frame_uniform_bytes
            .saturating_add(COLOR_UNIFORM_SIZE);
        if pre_need > self.uniform_capacity {
            let new_cap = pre_need.next_power_of_two().max(16_384);
            let old_buf = self.uniform_buffer;
            let old_s09 = self.replace_uniform_buffer_inner(new_cap);
            for bg in old_s09 {
                self.device.destroy_bind_group(bg);
            }
            self.device.destroy_buffer(old_buf);
        }
    }

    fn replace_uniform_buffer_inner(&mut self, new_cap: u64) -> [BindGroupId; 7] {
        let new_buf = self
            .device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui filter dynamic uniform buffer"),
                size: new_cap,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("filter grown uniform buffer");
        let (bg_c, bg_b, bg_s, bg_d) = Self::create_uniform_bind_groups(
            &self.device,
            new_buf,
            self.linear_sampler,
            self.uniform_bgl_color,
            self.uniform_bgl_blur,
            self.uniform_bgl_scale,
            self.uniform_bgl_shadow,
        );
        let old_f = [
            std::mem::replace(&mut self.uniform_bg_color, bg_c),
            std::mem::replace(&mut self.uniform_bg_blur, bg_b),
            std::mem::replace(&mut self.uniform_bg_scale, bg_s),
            std::mem::replace(&mut self.uniform_bg_shadow, bg_d),
        ];
        let old_s = self
            .s09
            .replace_uniform_buffer(new_buf, self.linear_sampler);
        self.uniform_buffer = new_buf;
        self.uniform_capacity = new_cap;
        [
            old_f[0], old_f[1], old_f[2], old_f[3], old_s[0], old_s[1], old_s[2],
        ]
    }

    /// 为紧随其后的单个滤镜/蒙版/仿射批次预留连续字节空间；超容时先将当前块刷入 GPU 并延迟退役（严禁覆写已录制偏移）。
    pub(super) fn ensure_uniform_headroom(&mut self, needed_bytes: u64) {
        let used = self.staging.as_bytes().len() as u64;
        let aligned_used = used.next_multiple_of(self.uniform_align);
        let required = aligned_used
            .saturating_add(needed_bytes)
            .saturating_add(COLOR_UNIFORM_SIZE);
        if required <= self.uniform_capacity {
            return;
        }
        if !self.staging.as_bytes().is_empty() {
            self.device
                .write_buffer(self.uniform_buffer, 0, self.staging.as_bytes())
                .expect("filter spilled uniform chunk upload");
            self.frame_total_uniform_bytes = self.frame_total_uniform_bytes.saturating_add(used);
        }
        let old_buf = self.uniform_buffer;
        let new_cap = needed_bytes
            .saturating_add(COLOR_UNIFORM_SIZE)
            .max(self.uniform_capacity.saturating_mul(2))
            .next_power_of_two()
            .max(16_384);
        let old_bgs = self.replace_uniform_buffer_inner(new_cap);
        self.retired_uniform_chunks.push((old_buf, old_bgs));
        self.staging.clear();
    }

    /// 精确估算一段 CSS 滤镜算子链在最坏金字塔深度下的最大对齐字节上界（杜绝低估溢出）。
    pub(super) fn estimate_ops_uniform_bytes(&self, ops: &[zenui_style::cascade::FilterOp]) -> u64 {
        let align = self.uniform_align;
        let color_stride = COLOR_UNIFORM_SIZE.next_multiple_of(align);
        let blur_stride = BLUR_UNIFORM_SIZE.next_multiple_of(align);
        let scale_stride = SCALE_UNIFORM_SIZE.next_multiple_of(align);
        let shadow_stride = SHADOW_UNIFORM_SIZE.next_multiple_of(align);
        let mut total = color_stride;
        for op in ops {
            total = total.saturating_add(match op {
                zenui_style::cascade::FilterOp::Blur(_) => scale_stride
                    .saturating_mul(32)
                    .saturating_add(blur_stride.saturating_mul(2)),
                zenui_style::cascade::FilterOp::DropShadow { .. } => scale_stride
                    .saturating_mul(32)
                    .saturating_add(blur_stride.saturating_mul(2))
                    .saturating_add(shadow_stride),
                _ => color_stride,
            });
        }
        total
    }

    /// 估算 `slot_count` 个小型 S09 Uniform（蒙版/仿射/拷贝）占用的最大对齐字节数。
    pub(super) fn estimate_small_slots_bytes(&self, slot_count: usize) -> u64 {
        ((slot_count as u64).saturating_add(2)).saturating_mul(self.uniform_align)
    }

    /// 单帧录制结束后一次性将当前活跃 Uniform 块上传至 GPU（每帧严格 1 次尾上传，杜绝帧内清零覆写）。
    pub(super) fn flush_frame_uniforms(&mut self) {
        let used = self.staging.as_bytes().len() as u64;
        if used > 0 {
            assert!(
                used <= self.uniform_capacity,
                "filter uniform staging ({used}) exceeded active chunk capacity ({})",
                self.uniform_capacity
            );
            self.device
                .write_buffer(self.uniform_buffer, 0, self.staging.as_bytes())
                .expect("filter uniform upload");
            self.frame_total_uniform_bytes = self.frame_total_uniform_bytes.saturating_add(used);
        }
        self.last_frame_uniform_bytes = self.frame_total_uniform_bytes;
    }

    pub(super) fn ensure_scratch_a(&mut self, w: u32, h: u32) {
        let reuse = self
            .scratch_a
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.scratch_a.take() {
                self.bg_cache.retire_texture(old);
            }
            self.scratch_a = Some(PooledTexture::create(
                &self.device,
                TransientResourceRole::FilterScratch,
                self.format,
                w,
                h,
                "zenui filter scratch A",
            ));
        }
    }

    pub(super) fn ensure_scratch_b(&mut self, w: u32, h: u32) {
        let reuse = self
            .scratch_b
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.scratch_b.take() {
                self.bg_cache.retire_texture(old);
            }
            self.scratch_b = Some(PooledTexture::create(
                &self.device,
                TransientResourceRole::FilterScratch,
                self.format,
                w,
                h,
                "zenui filter scratch B",
            ));
        }
    }

    pub(super) fn ensure_scratch_c(&mut self, w: u32, h: u32) {
        let reuse = self
            .scratch_c
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.scratch_c.take() {
                self.bg_cache.retire_texture(old);
            }
            self.scratch_c = Some(PooledTexture::create(
                &self.device,
                TransientResourceRole::FilterScratch,
                self.format,
                w,
                h,
                "zenui filter scratch C",
            ));
        }
    }

    pub(super) fn ensure_level_output(&mut self, index: usize, w: u32, h: u32) {
        if index < self.level_outputs.len() {
            if !self.level_outputs[index].matches_at_least(self.format, w, h) {
                let old = std::mem::replace(
                    &mut self.level_outputs[index],
                    PooledTexture::create(
                        &self.device,
                        TransientResourceRole::FilterScratch,
                        self.format,
                        w,
                        h,
                        "zenui filter level output",
                    ),
                );
                self.bg_cache.retire_texture(old);
            }
        } else {
            while self.level_outputs.len() <= index {
                self.level_outputs.push(PooledTexture::create(
                    &self.device,
                    TransientResourceRole::FilterScratch,
                    self.format,
                    w,
                    h,
                    "zenui filter level output",
                ));
            }
        }
    }

    /// 合并执行已调度的滤镜 pass 序列：相邻共享相同 `dst` 的安全 pass 共用单次 `RenderPass`，
    /// 每页首次写入 `ScratchB`、`ScratchC` 与 `LevelOutput` 时强制执行 `LoadOp::Clear(TRANSPARENT)`
    /// 以确保 1-texel 槽位保护带零脏像素残留，并从 `bg_cache` 零分配复用纹理绑定组。
    pub(super) fn encode_scheduled_passes(
        &mut self,
        recorder: &mut impl CommandRecorder,
        passes: &[ScheduledPass],
        use_backdrop_output: bool,
        output_page_idx: usize,
        cleared_output: &mut bool,
    ) {
        if passes.is_empty() {
            return;
        }
        let output_tex = if use_backdrop_output {
            &self.s09.backdrop_outputs[output_page_idx]
        } else {
            &self.level_outputs[output_page_idx]
        };
        let (scratch_a, scratch_b, scratch_c) = (&self.scratch_a, &self.scratch_b, &self.scratch_c);
        let resolve = |role: TexRole| -> &PooledTexture {
            match role {
                TexRole::ScratchA => scratch_a.as_ref().expect("scratch A"),
                TexRole::ScratchB => scratch_b.as_ref().expect("scratch B"),
                TexRole::ScratchC => scratch_c.as_ref().expect("scratch C"),
                TexRole::LevelOutput => output_tex,
            }
        };
        for pass in passes {
            let t0 = resolve(pass.src0);
            if let Some(src1) = pass.src1 {
                self.bg_cache.ensure_tex2(self.tex2_bgl, t0, resolve(src1));
            } else {
                self.bg_cache.ensure_tex1(self.tex1_bgl, t0);
            }
        }

        let mut cleared_scratch_b = false;
        let mut cleared_scratch_c = false;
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
            let clear_first = match run_dst {
                TexRole::LevelOutput if !*cleared_output => {
                    *cleared_output = true;
                    true
                }
                TexRole::ScratchB if !cleared_scratch_b => {
                    cleared_scratch_b = true;
                    true
                }
                TexRole::ScratchC if !cleared_scratch_c => {
                    cleared_scratch_c = true;
                    true
                }
                _ => false,
            };
            let dst_view = resolve(run_dst).view;
            let load_op = if clear_first {
                LoadOp::Clear(ClearColor::TRANSPARENT)
            } else {
                LoadOp::Load
            };
            let att = ColorAttachment {
                view: dst_view,
                load_op,
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui filter coalesced pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class: TargetOpacityClass::AlphaBearing,
            });
            let mut bound_kind: Option<FilterPassKind> = None;
            let mut bound_tex: Option<(u64, Option<u64>)> = None;
            while idx < passes.len() {
                let pass = &passes[idx];
                if pass.dst != run_dst || pass.src0 == run_dst || pass.src1 == Some(run_dst) {
                    break;
                }
                let (pipeline, u_bg) = match pass.kind {
                    FilterPassKind::Color => (self.color_pipeline, self.uniform_bg_color),
                    FilterPassKind::Blur => (self.blur_pipeline, self.uniform_bg_blur),
                    FilterPassKind::Scale => (self.scale_pipeline, self.uniform_bg_scale),
                    FilterPassKind::DropShadow => (self.shadow_pipeline, self.uniform_bg_shadow),
                };
                if bound_kind != Some(pass.kind) {
                    recorder.set_pipeline(pipeline);
                    bound_kind = Some(pass.kind);
                }
                recorder.set_bind_slots(0, u_bg, &[pass.uniform_offset]);
                let id0 = resolve(pass.src0).id;
                let tex_key = (id0, pass.src1.map(|s1| resolve(s1).id));
                if bound_tex != Some(tex_key) {
                    let bg = match tex_key.1 {
                        Some(id1) => self.bg_cache.get_tex2((id0, id1)),
                        None => self.bg_cache.get_tex1(id0),
                    };
                    recorder.set_bind_slots(1, bg, &[]);
                    bound_tex = Some(tex_key);
                }
                recorder.draw(0..4, 0..1);
                idx += 1;
            }
            recorder.end_render_pass();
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

#[cfg(test)]
#[path = "filter_pipeline_tests.rs"]
mod tests;

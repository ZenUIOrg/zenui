//! S09 统一 WGSL 蒙版合成、蒙版应用与仿射采样/全屏拷屏管线及离屏池（`#![forbid(unsafe_code)]`）。
//!
//! 复用 `filter.wgsl` 的 `SlotHeader` / `load_texel` / `sample_bilinear` 以及 `FilterPipelines` 的
//! 动态 Uniform 缓冲与纹理绑定组布局，无额外第三方依赖，无任何 `unsafe` 代码。

use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, Buffer, BufferBinding, BufferBindingType,
    BufferDescriptor, BufferUsages, Color, ColorTargetState, ColorWrites, CommandEncoder, Device,
    FragmentState, LoadOp, Operations, PipelineCompilationOptions, PipelineLayoutDescriptor,
    PrimitiveState, PrimitiveTopology, Queue, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipeline, RenderPipelineDescriptor, ShaderModuleDescriptor, ShaderSource, ShaderStages,
    StoreOp, TextureFormat, TextureView, VertexState,
};
use zenui_style::cascade::{MaskCompositeVal, MaskModeVal};

use super::filter_pipeline::{
    AtlasSlot, BindGroupCache, EdgeMode, PooledTexture, UniformStaging, WGSL_COMMON,
};

/// 连续闲置输出页修剪阈值（与 `filter_pipeline::IDLE_RECLAIM_FRAMES` 对齐）。
const IDLE_TRIM_FRAMES: u32 = 60;

const MASK_COMPOSITE_UNIFORM_SIZE: u64 = 80;
const APPLY_MASK_UNIFORM_SIZE: u64 = 80;
const AFFINE_SAMPLE_UNIFORM_SIZE: u64 = 96;

const WGSL_MASK_COMPOSITE_ENTRY: &str = r#"
struct MaskCompositeUniform {
    header: SlotHeader,
    mode_op_pad: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_mask: MaskCompositeUniform;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@group(1) @binding(1)
var accum_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_mask.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let src_off = vec2<i32>(round(u_mask.header.params.xy));
    let p = load_texel(src_tex, dst_xy + src_off, u_mask.header.src_rect, 0.0);
    var s: f32;
    if u_mask.mode_op_pad.x == 1u {
        // 预乘 sRGB 亮度：dot(unpremul_rgb, luma) * a == dot(premul_rgb, luma)，无除零奇点。
        s = clamp(dot(p.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    } else {
        s = clamp(p.a, 0.0, 1.0);
    }
    let op = u_mask.mode_op_pad.y;
    var cov: f32;
    if op == 0u {
        cov = s;
    } else {
        let d = clamp(load_texel(accum_tex, dst_xy, u_mask.header.dst_rect, 0.0).a, 0.0, 1.0);
        if op == 1u {
            cov = s + d * (1.0 - s);
        } else if op == 2u {
            cov = s * (1.0 - d);
        } else if op == 3u {
            cov = s * d;
        } else {
            cov = s * (1.0 - d) + d * (1.0 - s);
        }
    }
    cov = clamp(cov, 0.0, 1.0);
    return vec4<f32>(cov, cov, cov, cov);
}
"#;

const WGSL_APPLY_MASK_ENTRY: &str = r#"
struct ApplyMaskUniform {
    header: SlotHeader,
    mask_rect: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_apply: ApplyMaskUniform;

@group(1) @binding(0)
var content_tex: texture_2d<f32>;

@group(1) @binding(1)
var mask_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_apply.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let c_off = vec2<i32>(round(u_apply.header.params.xy));
    let m_off = vec2<i32>(round(u_apply.header.params.zw));
    let c = load_texel(content_tex, dst_xy + c_off, u_apply.header.src_rect, 0.0);
    let m = clamp(load_texel(mask_tex, dst_xy + m_off, u_apply.mask_rect, 0.0).a, 0.0, 1.0);
    return c * m;
}
"#;

const WGSL_AFFINE_SAMPLE_ENTRY: &str = r#"
struct AffineSampleUniform {
    header: SlotHeader,
    mat_ab_cd: vec4<f32>,
    trans_edge: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_aff: AffineSampleUniform;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_aff.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local_dst = frag_pos.xy - u_aff.header.dst_rect.xy;
    let src_pos = vec2<f32>(
        u_aff.mat_ab_cd.x * local_dst.x + u_aff.mat_ab_cd.z * local_dst.y + u_aff.trans_edge.x,
        u_aff.mat_ab_cd.y * local_dst.x + u_aff.mat_ab_cd.w * local_dst.y + u_aff.trans_edge.y,
    );
    return sample_bilinear(src_tex, src_pos, u_aff.header.src_rect, u_aff.trans_edge.z);
}
"#;

/// 蒙版单层合成算子编码（`0 = Set` 用于最底层，其余对应 CSS Masking 1 四算子）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MaskCompositeOp {
    Set,
    Add,
    Subtract,
    Intersect,
    Exclude,
}

impl MaskCompositeOp {
    pub(super) const fn from_css(v: MaskCompositeVal) -> Self {
        match v {
            MaskCompositeVal::Add => Self::Add,
            MaskCompositeVal::Subtract => Self::Subtract,
            MaskCompositeVal::Intersect => Self::Intersect,
            MaskCompositeVal::Exclude => Self::Exclude,
        }
    }

    const fn as_u32(self) -> u32 {
        match self {
            Self::Set => 0,
            Self::Add => 1,
            Self::Subtract => 2,
            Self::Intersect => 3,
            Self::Exclude => 4,
        }
    }
}

/// 将 CSS `mask-mode` 转换为着色器标志（梯度图层无矢量 `<mask>` 源时 `match-source` 遵循 CSS Masking 1 等同 `alpha`）。
pub(super) const fn mask_mode_u32(mode: MaskModeVal) -> u32 {
    match mode {
        MaskModeVal::Luminance => 1,
        MaskModeVal::Alpha | MaskModeVal::MatchSource => 0,
    }
}

impl UniformStaging {
    pub(super) fn push_mask_composite(
        &mut self,
        dst_slot: AtlasSlot,
        dst_tex_size: (u32, u32),
        src_slot: AtlasSlot,
        mode: MaskModeVal,
        op: MaskCompositeOp,
    ) -> u32 {
        let off = self.align_offset();
        self.push_header(dst_slot, dst_tex_size, src_slot, [0.0, 0.0]);
        self.push_u32(mask_mode_u32(mode));
        self.push_u32(op.as_u32());
        self.push_u32(0);
        self.push_u32(0);
        off
    }

    pub(super) fn push_apply_mask(
        &mut self,
        dst_slot: AtlasSlot,
        dst_tex_size: (u32, u32),
        content_slot: AtlasSlot,
        mask_slot: AtlasSlot,
    ) -> u32 {
        let off = self.align_offset();
        self.push_header(
            dst_slot,
            dst_tex_size,
            content_slot,
            [
                (mask_slot.x0 as f32) - (dst_slot.x0 as f32),
                (mask_slot.y0 as f32) - (dst_slot.y0 as f32),
            ],
        );
        self.push_vec4([
            mask_slot.x0 as f32,
            mask_slot.y0 as f32,
            mask_slot.x1() as f32,
            mask_slot.y1() as f32,
        ]);
        off
    }

    pub(super) fn push_affine_sample(
        &mut self,
        dst_slot: AtlasSlot,
        dst_tex_size: (u32, u32),
        src_rect: AtlasSlot,
        local_to_src: vello_gpu::kurbo::Affine,
        edge: EdgeMode,
    ) -> u32 {
        let off = self.align_offset();
        self.push_header(dst_slot, dst_tex_size, src_rect, [0.0, 0.0]);
        let [a, b, c, d, tx, ty] = local_to_src.as_coeffs();
        self.push_vec4([a as f32, b as f32, c as f32, d as f32]);
        self.push_vec4([tx as f32, ty as f32, edge.as_f32(), 0.0]);
        off
    }
}

/// S09 扩展管线种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum S09PassKind {
    MaskComposite,
    ApplyMask,
    AffineSample,
    /// 使用预乘 `SrcOver` 混合状态的仿射采样管线（用于在隔离透传表面与外层 Backdrop 表面间合成）。
    AffineSampleSrcOver,
}

/// 挂在 [`super::filter_pipeline::FilterPipelines`] 内的 S09 蒙版与背景滤镜管线/纹理池。
pub(super) struct S09Pipelines {
    format: TextureFormat,
    uniform_bgl_mask_comp: BindGroupLayout,
    uniform_bgl_apply_mask: BindGroupLayout,
    uniform_bgl_affine: BindGroupLayout,
    mask_comp_pipeline: RenderPipeline,
    apply_mask_pipeline: RenderPipeline,
    affine_pipeline: RenderPipeline,
    affine_src_over_pipeline: RenderPipeline,
    uniform_bg_mask_comp: BindGroup,
    uniform_bg_apply_mask: BindGroup,
    uniform_bg_affine: BindGroup,
    /// 供最终全屏拷屏（录制到调用方 `CommandEncoder`）独占的静态 96 B Uniform 缓冲，绝不与帧内动态暂存冲突。
    blit_uniform_buffer: Buffer,
    blit_uniform_bg: BindGroup,
    pub(super) mask_layer_tex: Option<PooledTexture>,
    pub(super) mask_accum_a: Option<PooledTexture>,
    pub(super) mask_accum_b: Option<PooledTexture>,
    /// 按 Backdrop 作用域递归深度分配的三联离屏表面（`depth * 3 + {0, 1, 2}`：`surf_a` / `surf_b` / `snap_surf`）。
    pub(super) backdrop_surfaces: Vec<PooledTexture>,
    /// 帧内各波次已滤波 `backdrop-filter` 图集输出页。
    pub(super) backdrop_outputs: Vec<PooledTexture>,
    recent_peak_bd_outputs: usize,
    bd_output_trim_frames: u32,
    recent_peak_bd_surfaces: usize,
    bd_surface_trim_frames: u32,
}

impl S09Pipelines {
    pub(super) fn new(
        device: &Device,
        format: TextureFormat,
        shared_uniform_buffer: &Buffer,
        tex1_bgl: &BindGroupLayout,
        tex2_bgl: &BindGroupLayout,
    ) -> Self {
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
        let uniform_bgl_mask_comp =
            make_uniform_bgl("zenui mask composite ubo bgl", MASK_COMPOSITE_UNIFORM_SIZE);
        let uniform_bgl_apply_mask =
            make_uniform_bgl("zenui apply mask ubo bgl", APPLY_MASK_UNIFORM_SIZE);
        let uniform_bgl_affine =
            make_uniform_bgl("zenui affine sample ubo bgl", AFFINE_SAMPLE_UNIFORM_SIZE);

        let make_pipeline = |label: &str,
                             entry_wgsl: &str,
                             u_bgl: &BindGroupLayout,
                             t_bgl: &BindGroupLayout,
                             blend: Option<wgpu::BlendState>| {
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
                        blend,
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

        let mask_comp_pipeline = make_pipeline(
            "zenui mask composite pipeline",
            WGSL_MASK_COMPOSITE_ENTRY,
            &uniform_bgl_mask_comp,
            tex2_bgl,
            None,
        );
        let apply_mask_pipeline = make_pipeline(
            "zenui apply mask pipeline",
            WGSL_APPLY_MASK_ENTRY,
            &uniform_bgl_apply_mask,
            tex2_bgl,
            None,
        );
        let affine_pipeline = make_pipeline(
            "zenui affine sample pipeline",
            WGSL_AFFINE_SAMPLE_ENTRY,
            &uniform_bgl_affine,
            tex1_bgl,
            None,
        );
        let affine_src_over_pipeline = make_pipeline(
            "zenui affine sample src-over pipeline",
            WGSL_AFFINE_SAMPLE_ENTRY,
            &uniform_bgl_affine,
            tex1_bgl,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );

        let (uniform_bg_mask_comp, uniform_bg_apply_mask, uniform_bg_affine) =
            Self::create_uniform_bind_groups(
                device,
                shared_uniform_buffer,
                &uniform_bgl_mask_comp,
                &uniform_bgl_apply_mask,
                &uniform_bgl_affine,
            );

        let blit_uniform_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("zenui backdrop final blit ubo"),
            size: AFFINE_SAMPLE_UNIFORM_SIZE,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blit_uniform_bg = device.create_bind_group(&BindGroupDescriptor {
            label: Some("zenui backdrop final blit ubo bg"),
            layout: &uniform_bgl_affine,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &blit_uniform_buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(AFFINE_SAMPLE_UNIFORM_SIZE),
                }),
            }],
        });

        Self {
            format,
            uniform_bgl_mask_comp,
            uniform_bgl_apply_mask,
            uniform_bgl_affine,
            mask_comp_pipeline,
            apply_mask_pipeline,
            affine_pipeline,
            affine_src_over_pipeline,
            uniform_bg_mask_comp,
            uniform_bg_apply_mask,
            uniform_bg_affine,
            blit_uniform_buffer,
            blit_uniform_bg,
            mask_layer_tex: None,
            mask_accum_a: None,
            mask_accum_b: None,
            backdrop_surfaces: Vec::new(),
            backdrop_outputs: Vec::new(),
            recent_peak_bd_outputs: 0,
            bd_output_trim_frames: 0,
            recent_peak_bd_surfaces: 0,
            bd_surface_trim_frames: 0,
        }
    }

    fn create_uniform_bind_groups(
        device: &Device,
        buffer: &Buffer,
        bgl_comp: &BindGroupLayout,
        bgl_apply: &BindGroupLayout,
        bgl_aff: &BindGroupLayout,
    ) -> (BindGroup, BindGroup, BindGroup) {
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
            make(
                "zenui mask composite ubo bg",
                bgl_comp,
                MASK_COMPOSITE_UNIFORM_SIZE,
            ),
            make(
                "zenui apply mask ubo bg",
                bgl_apply,
                APPLY_MASK_UNIFORM_SIZE,
            ),
            make(
                "zenui affine sample ubo bg",
                bgl_aff,
                AFFINE_SAMPLE_UNIFORM_SIZE,
            ),
        )
    }

    pub(super) fn rebind_uniform_buffer(&mut self, device: &Device, buffer: &Buffer) {
        let (bg_c, bg_a, bg_f) = Self::create_uniform_bind_groups(
            device,
            buffer,
            &self.uniform_bgl_mask_comp,
            &self.uniform_bgl_apply_mask,
            &self.uniform_bgl_affine,
        );
        self.uniform_bg_mask_comp = bg_c;
        self.uniform_bg_apply_mask = bg_a;
        self.uniform_bg_affine = bg_f;
    }

    pub(super) fn release_textures(&mut self) {
        self.mask_layer_tex = None;
        self.mask_accum_a = None;
        self.mask_accum_b = None;
        self.backdrop_surfaces.clear();
        self.backdrop_outputs.clear();
        self.recent_peak_bd_outputs = 0;
        self.bd_output_trim_frames = 0;
        self.recent_peak_bd_surfaces = 0;
        self.bd_surface_trim_frames = 0;
    }

    pub(super) fn ensure_mask_layer_tex(
        &mut self,
        device: &Device,
        bg_cache: &mut BindGroupCache,
        w: u32,
        h: u32,
    ) {
        let reuse = self
            .mask_layer_tex
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.mask_layer_tex.take() {
                bg_cache.evict(old.id);
            }
            self.mask_layer_tex = Some(PooledTexture::create(
                device,
                self.format,
                w,
                h,
                "zenui mask layer scratch",
            ));
        }
    }

    pub(super) fn ensure_mask_accum_a(
        &mut self,
        device: &Device,
        bg_cache: &mut BindGroupCache,
        w: u32,
        h: u32,
    ) {
        let reuse = self
            .mask_accum_a
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.mask_accum_a.take() {
                bg_cache.evict(old.id);
            }
            self.mask_accum_a = Some(PooledTexture::create(
                device,
                self.format,
                w,
                h,
                "zenui mask accum A",
            ));
        }
    }

    pub(super) fn ensure_mask_accum_b(
        &mut self,
        device: &Device,
        bg_cache: &mut BindGroupCache,
        w: u32,
        h: u32,
    ) {
        let reuse = self
            .mask_accum_b
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse {
            if let Some(old) = self.mask_accum_b.take() {
                bg_cache.evict(old.id);
            }
            self.mask_accum_b = Some(PooledTexture::create(
                device,
                self.format,
                w,
                h,
                "zenui mask accum B",
            ));
        }
    }

    pub(super) fn ensure_backdrop_surface(
        &mut self,
        device: &Device,
        bg_cache: &mut BindGroupCache,
        index: usize,
        w: u32,
        h: u32,
    ) {
        if index < self.backdrop_surfaces.len() {
            if !self.backdrop_surfaces[index].matches_at_least(self.format, w, h) {
                let old_id = self.backdrop_surfaces[index].id;
                bg_cache.evict(old_id);
                self.backdrop_surfaces[index] =
                    PooledTexture::create(device, self.format, w, h, "zenui backdrop surface");
            }
        } else {
            while self.backdrop_surfaces.len() <= index {
                self.backdrop_surfaces.push(PooledTexture::create(
                    device,
                    self.format,
                    w,
                    h,
                    "zenui backdrop surface",
                ));
            }
        }
    }

    pub(super) fn ensure_backdrop_output(
        &mut self,
        device: &Device,
        bg_cache: &mut BindGroupCache,
        index: usize,
        w: u32,
        h: u32,
    ) {
        if index < self.backdrop_outputs.len() {
            if !self.backdrop_outputs[index].matches_at_least(self.format, w, h) {
                let old_id = self.backdrop_outputs[index].id;
                bg_cache.evict(old_id);
                self.backdrop_outputs[index] =
                    PooledTexture::create(device, self.format, w, h, "zenui backdrop output");
            }
        } else {
            while self.backdrop_outputs.len() <= index {
                self.backdrop_outputs.push(PooledTexture::create(
                    device,
                    self.format,
                    w,
                    h,
                    "zenui backdrop output",
                ));
            }
        }
    }

    pub(super) fn note_used_backdrop_resources(
        &mut self,
        bg_cache: &mut BindGroupCache,
        used_surfaces: usize,
        used_outputs: usize,
    ) {
        if used_outputs < self.backdrop_outputs.len() {
            self.recent_peak_bd_outputs = self.recent_peak_bd_outputs.max(used_outputs);
            self.bd_output_trim_frames = self.bd_output_trim_frames.saturating_add(1);
            if self.bd_output_trim_frames >= IDLE_TRIM_FRAMES {
                for dropped in self.backdrop_outputs.drain(self.recent_peak_bd_outputs..) {
                    bg_cache.evict(dropped.id);
                }
                self.recent_peak_bd_outputs = 0;
                self.bd_output_trim_frames = 0;
            }
        } else {
            self.recent_peak_bd_outputs = 0;
            self.bd_output_trim_frames = 0;
        }
        if used_surfaces < self.backdrop_surfaces.len() {
            self.recent_peak_bd_surfaces = self.recent_peak_bd_surfaces.max(used_surfaces);
            self.bd_surface_trim_frames = self.bd_surface_trim_frames.saturating_add(1);
            if self.bd_surface_trim_frames >= IDLE_TRIM_FRAMES {
                for dropped in self.backdrop_surfaces.drain(self.recent_peak_bd_surfaces..) {
                    bg_cache.evict(dropped.id);
                }
                self.recent_peak_bd_surfaces = 0;
                self.bd_surface_trim_frames = 0;
            }
        } else {
            self.recent_peak_bd_surfaces = 0;
            self.bd_surface_trim_frames = 0;
        }
    }

    /// 在单次 `RenderPass` 中合批绘制多个同目标蒙版/仿射采样 pass（支持同 pass 内切换管线/绑定组与动态偏移）。
    pub(super) fn encode_pass_batch<'a>(
        &self,
        encoder: &mut CommandEncoder,
        dst_view: &TextureView,
        clear_target: bool,
        draws: impl IntoIterator<Item = (S09PassKind, &'a BindGroup, u32)>,
    ) {
        let mut iter = draws.into_iter().peekable();
        if iter.peek().is_none() {
            return;
        }
        let load = if clear_target {
            LoadOp::Clear(Color::TRANSPARENT)
        } else {
            LoadOp::Load
        };
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui s09 coalesced pass"),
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
        let mut bound_kind: Option<S09PassKind> = None;
        for (kind, tex_bg, uniform_offset) in iter {
            let (pipeline, u_bg) = match kind {
                S09PassKind::MaskComposite => {
                    (&self.mask_comp_pipeline, &self.uniform_bg_mask_comp)
                }
                S09PassKind::ApplyMask => (&self.apply_mask_pipeline, &self.uniform_bg_apply_mask),
                S09PassKind::AffineSample => (&self.affine_pipeline, &self.uniform_bg_affine),
                S09PassKind::AffineSampleSrcOver => {
                    (&self.affine_src_over_pipeline, &self.uniform_bg_affine)
                }
            };
            if bound_kind != Some(kind) {
                pass.set_pipeline(pipeline);
                bound_kind = Some(kind);
            }
            pass.set_bind_group(0, u_bg, &[uniform_offset]);
            pass.set_bind_group(1, tex_bg, &[]);
            pass.draw(0..4, 0..1);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_pass(
        &self,
        encoder: &mut CommandEncoder,
        kind: S09PassKind,
        dst_view: &TextureView,
        clear_target: bool,
        tex_bg: &BindGroup,
        uniform_offset: u32,
    ) {
        self.encode_pass_batch(
            encoder,
            dst_view,
            clear_target,
            std::iter::once((kind, tex_bg, uniform_offset)),
        );
    }

    /// 将最终合成的根 Backdrop 表面 1:1 拷屏至调用方 `target` 渲染目标（零堆分配独占静态 Uniform 缓冲）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_final_blit(
        &self,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        dst_view: &TextureView,
        src_tex_bg: &BindGroup,
        width: u32,
        height: u32,
        dst_size: (u32, u32),
    ) {
        let mut bytes = [0_u8; 96];
        let mut off = 0usize;
        let mut write_f32 = |v: f32| {
            bytes[off..off + 4].copy_from_slice(&v.to_le_bytes());
            off += 4;
        };
        let w = width as f32;
        let h = height as f32;
        let inv_dw = 1.0 / dst_size.0.max(1) as f32;
        let inv_dh = 1.0 / dst_size.1.max(1) as f32;
        // SlotHeader: dst_rect, dst_inv_size, src_rect, params
        for v in [
            0.0,
            0.0,
            w,
            h,
            inv_dw,
            inv_dh,
            dst_size.0 as f32,
            dst_size.1 as f32,
            0.0,
            0.0,
            w,
            h,
            0.0,
            0.0,
            0.0,
            0.0,
            // mat_ab_cd (IDENTITY)
            1.0,
            0.0,
            0.0,
            1.0,
            // trans_edge (0, 0, EdgeMode::Clamp, 0)
            0.0,
            0.0,
            EdgeMode::Clamp.as_f32(),
            0.0,
        ] {
            write_f32(v);
        }
        queue.write_buffer(&self.blit_uniform_buffer, 0, &bytes);
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui backdrop final blit"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: dst_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.affine_pipeline);
        pass.set_bind_group(0, &self.blit_uniform_bg, &[0]);
        pass.set_bind_group(1, src_tex_bg, &[]);
        pass.draw(0..4, 0..1);
    }
}

//! 原生 GPU 实例化 SDF 渲染管线（`#![forbid(unsafe_code)]`）。
//!
//! 按需懒编译四条独立极简实例化管线（零动态数组、零循环展开爆炸）：
//! - `quad_pipeline`：闭式四角独立圆角矩形、实线边框环与 2-stop sRGB 线性渐变；
//! - `shadow_ring_pipeline`：闭式单调包含锐利外阴影（Tailwind `ring-*` / 同心 spread / 矩形平移）；
//! - `shadow_blur_pipeline`：解析高斯误差函数模糊圆角外阴影（uniform 步长防 FXC 展开）；
//! - `shadow_sharp_offset_pipeline`：偏移圆角锐利外阴影（自适应轴无数组求积，仅极罕见场景按需编译）。
//!
//! 所有实例顶点属性均通过 `to_le_bytes()` 显式打包，零 `unsafe`、零 `bytemuck`；
//! 单帧内 Pre-Vello 与 Post-Vello 阶段共享同一对可自动扩容的 GPU 实例缓冲，每帧最多一次
//! `queue.write_buffer` 上传，杜绝多阶段写入覆盖竞态。

use std::ops::Range;

use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, BlendState, Buffer, BufferAddress,
    BufferBinding, BufferBindingType, BufferDescriptor, BufferUsages, Color, ColorTargetState,
    ColorWrites, CommandEncoder, Device, FragmentState, LoadOp, Operations,
    PipelineCompilationOptions, PipelineLayout, PipelineLayoutDescriptor, PrimitiveState,
    PrimitiveTopology, Queue, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline,
    RenderPipelineDescriptor, ShaderModuleDescriptor, ShaderSource, ShaderStages, StoreOp,
    TextureFormat, TextureView, VertexAttribute, VertexBufferLayout, VertexFormat, VertexState,
    VertexStepMode,
};

const WGSL_SDF_QUAD: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_quad.wgsl")
);
const WGSL_SDF_SHADOW_RING: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_shadow_ring.wgsl")
);
const WGSL_SDF_SHADOW_BLUR: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_shadow_blur.wgsl")
);
const WGSL_SDF_SHADOW_SHARP_OFFSET: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_shadow_sharp_offset.wgsl")
);

const QUAD_STRIDE: BufferAddress = 112;
const SHADOW_STRIDE: BufferAddress = 96;
const VIEWPORT_UNIFORM_SIZE: u64 = 32;
const INTEGRAL_CAP_STEPS: u32 = 16;

const QUAD_ATTRS: [VertexAttribute; 7] = [
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 0,
        shader_location: 0,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 16,
        shader_location: 1,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 32,
        shader_location: 2,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 48,
        shader_location: 3,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 64,
        shader_location: 4,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 80,
        shader_location: 5,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 96,
        shader_location: 6,
    },
];

const SHADOW_ATTRS: [VertexAttribute; 6] = [
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 0,
        shader_location: 0,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 16,
        shader_location: 1,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 32,
        shader_location: 2,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 48,
        shader_location: 3,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 64,
        shader_location: 4,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 80,
        shader_location: 5,
    },
];

/// 外阴影渲染管线分流类别（同类型连续实例自动合批，未用到的类别永不编译 PSO）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShadowKind {
    /// 闭式单调包含锐利环（`C ⊆ S` / `S ⊆ C`）或无圆角矩形平移锐利阴影。
    Ring,
    /// 高斯模糊外阴影（`sigma > 1e-4`）。
    Blur,
    /// 偏移圆角锐利外阴影（非单调包含且存在圆角）。
    SharpOffset,
}

/// 单个实例化 SDF 圆角矩形 / 边框 / 线性渐变图元（112 B）。
#[derive(Clone, Copy, Debug)]
pub(super) struct QuadInstance {
    pub(super) bounds: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) radii: [f32; 4],
    pub(super) border_widths: [f32; 4],
    pub(super) bg_color: [f32; 4],
    pub(super) border_or_bg2: [f32; 4],
    pub(super) extra: [f32; 4],
}

/// 单个实例化 SDF 外阴影图元（96 B 顶点数据 + 管线分流类别）。
#[derive(Clone, Copy, Debug)]
pub(super) struct ShadowInstance {
    pub(super) kind: ShadowKind,
    pub(super) shadow_bounds: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) cutout_bounds: [f32; 4],
    pub(super) cutout_radii: [f32; 4],
    pub(super) color: [f32; 4],
    pub(super) params: [f32; 4],
}

/// 单个 SDF 阶段内的保序合批绘制段（保持阴影与相邻矩形之间的精确 Z-order）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SdfDrawRun {
    Quads(Range<u32>),
    Shadows { kind: ShadowKind, range: Range<u32> },
}

/// 一帧内 Pre-Vello 与 Post-Vello 两个阶段共用的实例字节暂存缓冲与绘制段清单。
#[derive(Default)]
pub(super) struct SdfBatchBuffers {
    quad_bytes: Vec<u8>,
    shadow_bytes: Vec<u8>,
    quad_count: u32,
    shadow_count: u32,
    pub(super) pre_runs: Vec<SdfDrawRun>,
    pub(super) post_runs: Vec<SdfDrawRun>,
}

impl SdfBatchBuffers {
    pub(super) fn clear(&mut self) {
        self.quad_bytes.clear();
        self.shadow_bytes.clear();
        self.quad_count = 0;
        self.shadow_count = 0;
        self.pre_runs.clear();
        self.post_runs.clear();
    }

    pub(super) fn has_pre(&self) -> bool {
        !self.pre_runs.is_empty()
    }

    pub(super) fn has_post(&self) -> bool {
        !self.post_runs.is_empty()
    }

    pub(super) fn push_quad(&mut self, is_post: bool, inst: QuadInstance) {
        let idx = self.quad_count;
        self.quad_count += 1;
        pack_quad(&mut self.quad_bytes, inst);
        let runs = if is_post {
            &mut self.post_runs
        } else {
            &mut self.pre_runs
        };
        if let Some(SdfDrawRun::Quads(range)) = runs.last_mut()
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Quads(idx..(idx + 1)));
        }
    }

    pub(super) fn push_shadow(&mut self, is_post: bool, inst: ShadowInstance) {
        let idx = self.shadow_count;
        self.shadow_count += 1;
        pack_shadow(&mut self.shadow_bytes, inst);
        let runs = if is_post {
            &mut self.post_runs
        } else {
            &mut self.pre_runs
        };
        if let Some(SdfDrawRun::Shadows { kind, range }) = runs.last_mut()
            && *kind == inst.kind
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Shadows {
                kind: inst.kind,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) const fn total_quads(&self) -> u32 {
        self.quad_count
    }

    pub(super) const fn total_shadows(&self) -> u32 {
        self.shadow_count
    }
}

#[inline]
fn push_vec4(out: &mut Vec<u8>, v: [f32; 4]) {
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
}

fn pack_quad(out: &mut Vec<u8>, q: QuadInstance) {
    push_vec4(out, q.bounds);
    push_vec4(out, q.clip_rect);
    push_vec4(out, q.radii);
    push_vec4(out, q.border_widths);
    push_vec4(out, q.bg_color);
    push_vec4(out, q.border_or_bg2);
    push_vec4(out, q.extra);
}

fn pack_shadow(out: &mut Vec<u8>, s: ShadowInstance) {
    push_vec4(out, s.shadow_bounds);
    push_vec4(out, s.clip_rect);
    push_vec4(out, s.cutout_bounds);
    push_vec4(out, s.cutout_radii);
    push_vec4(out, s.color);
    push_vec4(out, s.params);
}

fn create_quad_pipeline(
    device: &Device,
    layout: &PipelineLayout,
    format: TextureFormat,
) -> RenderPipeline {
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("zenui sdf quad shader"),
        source: ShaderSource::Wgsl(WGSL_SDF_QUAD.into()),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("zenui sdf quad pipeline"),
        layout: Some(layout),
        vertex: VertexState {
            module: &module,
            entry_point: Some("vs_quad"),
            buffers: &[Some(VertexBufferLayout {
                array_stride: QUAD_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &QUAD_ATTRS,
            })],
            compilation_options: PipelineCompilationOptions::default(),
        },
        fragment: Some(FragmentState {
            module: &module,
            entry_point: Some("fs_quad"),
            targets: &[Some(ColorTargetState {
                format,
                blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
}

fn create_shadow_pipeline(
    device: &Device,
    layout: &PipelineLayout,
    format: TextureFormat,
    kind: ShadowKind,
) -> RenderPipeline {
    let (label, fs_entry, wgsl) = match kind {
        ShadowKind::Ring => (
            "zenui sdf shadow ring",
            "fs_shadow_ring",
            WGSL_SDF_SHADOW_RING,
        ),
        ShadowKind::Blur => (
            "zenui sdf shadow blur",
            "fs_shadow_blur",
            WGSL_SDF_SHADOW_BLUR,
        ),
        ShadowKind::SharpOffset => (
            "zenui sdf shadow sharp offset",
            "fs_shadow_sharp_offset",
            WGSL_SDF_SHADOW_SHARP_OFFSET,
        ),
    };
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some(label),
        source: ShaderSource::Wgsl(wgsl.into()),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: VertexState {
            module: &module,
            entry_point: Some("vs_shadow"),
            buffers: &[Some(VertexBufferLayout {
                array_stride: SHADOW_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &SHADOW_ATTRS,
            })],
            compilation_options: PipelineCompilationOptions::default(),
        },
        fragment: Some(FragmentState {
            module: &module,
            entry_point: Some(fs_entry),
            targets: &[Some(ColorTargetState {
                format,
                blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
}

/// 挂在 [`super::GpuRenderer`] 内的按需懒编译原生 GPU SDF 管线与持久化实例缓冲。
pub(super) struct SdfPipelines {
    format: TextureFormat,
    _vp_bgl: BindGroupLayout,
    layout: PipelineLayout,
    quad_pipeline: Option<RenderPipeline>,
    shadow_ring_pipeline: Option<RenderPipeline>,
    shadow_blur_pipeline: Option<RenderPipeline>,
    shadow_sharp_offset_pipeline: Option<RenderPipeline>,
    viewport_buffer: Buffer,
    viewport_bg: BindGroup,
    last_target_size: (u32, u32),
    quad_buffer: Option<Buffer>,
    quad_capacity: u64,
    shadow_buffer: Option<Buffer>,
    shadow_capacity: u64,
}

impl SdfPipelines {
    pub(super) fn new(device: &Device, format: TextureFormat) -> Self {
        let vp_bgl = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("zenui sdf viewport bgl"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(VIEWPORT_UNIFORM_SIZE),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("zenui sdf pipeline layout"),
            bind_group_layouts: &[Some(&vp_bgl)],
            immediate_size: 0,
        });
        let viewport_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("zenui sdf viewport ubo"),
            size: VIEWPORT_UNIFORM_SIZE,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let viewport_bg = device.create_bind_group(&BindGroupDescriptor {
            label: Some("zenui sdf viewport bg"),
            layout: &vp_bgl,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &viewport_buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(VIEWPORT_UNIFORM_SIZE),
                }),
            }],
        });

        Self {
            format,
            _vp_bgl: vp_bgl,
            layout,
            quad_pipeline: None,
            shadow_ring_pipeline: None,
            shadow_blur_pipeline: None,
            shadow_sharp_offset_pipeline: None,
            viewport_buffer,
            viewport_bg,
            last_target_size: (0, 0),
            quad_buffer: None,
            quad_capacity: 0,
            shadow_buffer: None,
            shadow_capacity: 0,
        }
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    fn ensure_pipelines_for_runs(&mut self, device: &Device, runs: &[SdfDrawRun]) {
        for run in runs {
            match run {
                SdfDrawRun::Quads(range) if range.start < range.end => {
                    if self.quad_pipeline.is_none() {
                        self.quad_pipeline =
                            Some(create_quad_pipeline(device, &self.layout, self.format));
                    }
                }
                SdfDrawRun::Shadows { kind, range } if range.start < range.end => {
                    let slot = match kind {
                        ShadowKind::Ring => &mut self.shadow_ring_pipeline,
                        ShadowKind::Blur => &mut self.shadow_blur_pipeline,
                        ShadowKind::SharpOffset => &mut self.shadow_sharp_offset_pipeline,
                    };
                    if slot.is_none() {
                        *slot = Some(create_shadow_pipeline(
                            device,
                            &self.layout,
                            self.format,
                            *kind,
                        ));
                    }
                }
                _ => {}
            }
        }
    }

    /// 按需编译本帧实际命中的管线并一次性上传全部 Pre/Post 实例与目标尺寸 Uniform（稳态零缓冲重建）。
    pub(super) fn upload_frame(
        &mut self,
        device: &Device,
        queue: &Queue,
        target_tex_size: (u32, u32),
        batches: &SdfBatchBuffers,
    ) {
        self.ensure_pipelines_for_runs(device, &batches.pre_runs);
        self.ensure_pipelines_for_runs(device, &batches.post_runs);

        let tw = target_tex_size.0.max(1);
        let th = target_tex_size.1.max(1);
        if self.last_target_size != (tw, th) {
            let mut vp_bytes = [0_u8; VIEWPORT_UNIFORM_SIZE as usize];
            let vals = [2.0 / tw as f32, 2.0 / th as f32, tw as f32, th as f32];
            for (i, v) in vals.iter().enumerate() {
                vp_bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
            }
            vp_bytes[16..20].copy_from_slice(&INTEGRAL_CAP_STEPS.to_le_bytes());
            queue.write_buffer(&self.viewport_buffer, 0, &vp_bytes);
            self.last_target_size = (tw, th);
        }

        if !batches.quad_bytes.is_empty() {
            let needed = batches.quad_bytes.len() as u64;
            if needed > self.quad_capacity || self.quad_buffer.is_none() {
                let new_cap = needed.next_power_of_two().max(QUAD_STRIDE * 64);
                self.quad_buffer = Some(device.create_buffer(&BufferDescriptor {
                    label: Some("zenui sdf quad instances"),
                    size: new_cap,
                    usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                self.quad_capacity = new_cap;
            }
            queue.write_buffer(
                self.quad_buffer.as_ref().expect("quad buffer initialized"),
                0,
                &batches.quad_bytes,
            );
        }

        if !batches.shadow_bytes.is_empty() {
            let needed = batches.shadow_bytes.len() as u64;
            if needed > self.shadow_capacity || self.shadow_buffer.is_none() {
                let new_cap = needed.next_power_of_two().max(SHADOW_STRIDE * 32);
                self.shadow_buffer = Some(device.create_buffer(&BufferDescriptor {
                    label: Some("zenui sdf shadow instances"),
                    size: new_cap,
                    usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                self.shadow_capacity = new_cap;
            }
            queue.write_buffer(
                self.shadow_buffer
                    .as_ref()
                    .expect("shadow buffer initialized"),
                0,
                &batches.shadow_bytes,
            );
        }
    }

    /// 录制单阶段（Pre-Vello 或 Post-Vello）全部 SDF 绘制段进单个 `RenderPass`。
    pub(super) fn encode_runs(
        &self,
        encoder: &mut CommandEncoder,
        target_view: &TextureView,
        clear_color: Option<Color>,
        runs: &[SdfDrawRun],
    ) {
        if runs.is_empty() && clear_color.is_none() {
            return;
        }
        let load = match clear_color {
            Some(c) => LoadOp::Clear(c),
            None => LoadOp::Load,
        };
        let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target_view,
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
        if runs.is_empty() {
            return;
        }
        rp.set_bind_group(0, &self.viewport_bg, &[]);
        // `0 = None, 1 = Quad, 2 = Ring, 3 = Blur, 4 = SharpOffset`
        let mut active_pipe = 0_u8;
        let mut active_vb = 0_u8;
        for run in runs {
            match run {
                SdfDrawRun::Quads(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    if active_pipe != 1 {
                        rp.set_pipeline(self.quad_pipeline.as_ref().expect("quad pipeline ready"));
                        active_pipe = 1;
                    }
                    if active_vb != 1 {
                        rp.set_vertex_buffer(
                            0,
                            self.quad_buffer
                                .as_ref()
                                .expect("quad buffer ready")
                                .slice(..),
                        );
                        active_vb = 1;
                    }
                    rp.draw(0..4, range.clone());
                }
                SdfDrawRun::Shadows { kind, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let (pipe_id, pipe) = match kind {
                        ShadowKind::Ring => (
                            2_u8,
                            self.shadow_ring_pipeline
                                .as_ref()
                                .expect("shadow ring pipeline ready"),
                        ),
                        ShadowKind::Blur => (
                            3_u8,
                            self.shadow_blur_pipeline
                                .as_ref()
                                .expect("shadow blur pipeline ready"),
                        ),
                        ShadowKind::SharpOffset => (
                            4_u8,
                            self.shadow_sharp_offset_pipeline
                                .as_ref()
                                .expect("shadow sharp offset pipeline ready"),
                        ),
                    };
                    if active_pipe != pipe_id {
                        rp.set_pipeline(pipe);
                        active_pipe = pipe_id;
                    }
                    if active_vb != 2 {
                        rp.set_vertex_buffer(
                            0,
                            self.shadow_buffer
                                .as_ref()
                                .expect("shadow buffer ready")
                                .slice(..),
                        );
                        active_vb = 2;
                    }
                    rp.draw(0..4, range.clone());
                }
            }
        }
    }
}

/// 将 RGBA 字节转换为与 `vello_gpu` `ClearSettings` 一致的预乘 `wgpu::Color`。
pub(super) fn premul_clear_color(rgba: [u8; 4]) -> Color {
    let a = f64::from(rgba[3]) / 255.0;
    Color {
        r: (f64::from(rgba[0]) / 255.0) * a,
        g: (f64::from(rgba[1]) / 255.0) * a,
        b: (f64::from(rgba[2]) / 255.0) * a,
        a,
    }
}

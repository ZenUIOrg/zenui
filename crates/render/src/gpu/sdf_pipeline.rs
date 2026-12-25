//! 原生 GPU 实例化 SDF 渲染管线（`#![forbid(unsafe_code)]`）。
//!
//! 按需懒编译八条独立极简实例化管线（零动态数组、零循环展开爆炸）：
//! - `quad_pipeline`：闭式四角独立圆角矩形、实线边框环与 2-stop sRGB 线性渐变；
//! - `quad_dashed_pipeline`：虚线边框特化管线（仅当帧内存在虚线边框时按需编译，零启动编译开销）；
//! - `shadow_ring_pipeline`：闭式单调包含锐利外阴影（Tailwind `ring-*` / 同心 spread / 矩形平移）；
//! - `shadow_blur_pipeline`：解析高斯误差函数模糊圆角外阴影（uniform 步长防 FXC 展开）；
//! - `shadow_sharp_offset_pipeline`：偏移圆角锐利外阴影（自适应轴无数组求积，仅极罕见场景按需编译）；
//! - `sprite_pipeline`：`R8Unorm` 共享字形/仿射旋转图标精灵管线（最近邻/双线性双采样）；
//! - `clear_pipeline`：全屏三角形无混合裁剪清屏管线，支撑零 `scratch` 纯 SDF 局部提交；
//! - `layer_blit_pipeline`：纯 SDF 隔离不透明度组离屏图层贴回管线。
//!
//! 所有实例顶点属性均通过 `to_le_bytes()` 显式打包，零 `unsafe`、零 `bytemuck`；
//! 单帧内 Pre-Vello、Post-Vello 与离屏不透明度阶段共享同一组可自动扩容的 GPU 实例缓冲，
//! 每帧最多一次 `queue.write_buffer` 上传，杜绝多阶段写入覆盖竞态。

use std::ops::Range;

use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, BlendState, Buffer, BufferAddress,
    BufferBinding, BufferBindingType, BufferDescriptor, BufferUsages, Color, ColorTargetState,
    ColorWrites, CommandEncoder, Device, FragmentState, LoadOp, Operations,
    PipelineCompilationOptions, PipelineLayout, PipelineLayoutDescriptor, PrimitiveState,
    PrimitiveTopology, Queue, RenderPass, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipeline, RenderPipelineDescriptor, ShaderModuleDescriptor, ShaderSource, ShaderStages,
    StoreOp, TextureFormat, TextureView, VertexAttribute, VertexBufferLayout, VertexFormat,
    VertexState, VertexStepMode,
};

use super::sdf_atlas::SdfMaskAtlas;

const WGSL_SDF_QUAD: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_quad.wgsl")
);
const WGSL_SDF_QUAD_DASHED: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_quad_dashed.wgsl")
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
const WGSL_SDF_SPRITE: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_sprite.wgsl")
);
const WGSL_SDF_LAYER: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_layer.wgsl")
);
const WGSL_SDF_CLEAR: &str = concat!(
    include_str!("sdf_common.wgsl"),
    r#"
@vertex
fn vs_clear(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = select(-1.0, 3.0, vi == 1u);
    let y = select(-1.0, 3.0, vi == 2u);
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_clear() -> @location(0) vec4<f32> {
    return u_vp.clear_color;
}
"#
);

const QUAD_STRIDE: BufferAddress = 112;
const SHADOW_STRIDE: BufferAddress = 96;
const SPRITE_STRIDE: BufferAddress = 80;
const LAYER_BLIT_STRIDE: BufferAddress = 64;
const VIEWPORT_UNIFORM_SIZE: u64 = 48;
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

const SPRITE_ATTRS: [VertexAttribute; 5] = [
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
];

const LAYER_BLIT_ATTRS: [VertexAttribute; 4] = [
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
];

/// 圆角矩形渲染管线分流类别（未出现虚线边框时永不编译虚线特化 PSO）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QuadKind {
    /// 纯色、实线边框或 2-stop 线性渐变（`mode <= 2.5`）。
    Basic,
    /// 闭合环精确解析虚线边框（`mode > 2.5`）。
    Dashed,
}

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

/// 单个实例化 `R8Unorm` 字形或仿射旋转图标精灵图元（80 B）。
#[derive(Clone, Copy, Debug)]
pub(super) struct SpriteInstance {
    /// `[origin_x, origin_y, axis_x.x, axis_x.y]`（物理像素）。
    pub(super) origin_axis_x: [f32; 4],
    /// `[axis_y.x, axis_y.y, use_linear (> 0.5 双线性), 0.0]`。
    pub(super) axis_y_flags: [f32; 4],
    /// `[u0, v0, u1, v1]`（1024×1024 图集归一化 UV）。
    pub(super) uv_rect: [f32; 4],
    /// 物理像素裁剪盒 `[x0, y0, x1, y1]`。
    pub(super) clip_rect: [f32; 4],
    /// 直通 RGBA 颜色 `[0..1]`。
    pub(super) color: [f32; 4],
}

/// 单个纯 SDF 隔离不透明度组离屏贴回图元（64 B）。
#[derive(Clone, Copy, Debug)]
pub(super) struct LayerBlitInstance {
    pub(super) dst_rect: [f32; 4],
    pub(super) uv_rect: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) params: [f32; 4],
}

/// 单个 SDF 阶段内的保序合批绘制段（保持阴影、矩形、精灵与不透明度贴回之间的精确 Z-order）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SdfDrawRun {
    Quads { kind: QuadKind, range: Range<u32> },
    Shadows { kind: ShadowKind, range: Range<u32> },
    Sprites(Range<u32>),
    LayerBlits(Range<u32>),
}

/// 指示实例推送目标阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SdfPassTarget {
    Pre,
    Post,
    Opacity,
}

/// 一帧内 Pre-Vello、Post-Vello 与离屏不透明度三个阶段共用的实例字节暂存缓冲与绘制段清单。
#[derive(Default)]
pub(super) struct SdfBatchBuffers {
    quad_bytes: Vec<u8>,
    shadow_bytes: Vec<u8>,
    sprite_bytes: Vec<u8>,
    layer_blit_bytes: Vec<u8>,
    quad_count: u32,
    shadow_count: u32,
    sprite_count: u32,
    layer_blit_count: u32,
    pub(super) pre_runs: Vec<SdfDrawRun>,
    pub(super) post_runs: Vec<SdfDrawRun>,
    pub(super) opacity_runs: Vec<SdfDrawRun>,
}

impl SdfBatchBuffers {
    pub(super) fn clear(&mut self) {
        self.quad_bytes.clear();
        self.shadow_bytes.clear();
        self.sprite_bytes.clear();
        self.layer_blit_bytes.clear();
        self.quad_count = 0;
        self.shadow_count = 0;
        self.sprite_count = 0;
        self.layer_blit_count = 0;
        self.pre_runs.clear();
        self.post_runs.clear();
        self.opacity_runs.clear();
    }

    pub(super) fn has_pre(&self) -> bool {
        !self.pre_runs.is_empty()
    }

    pub(super) fn has_post(&self) -> bool {
        !self.post_runs.is_empty()
    }

    pub(super) fn has_opacity(&self) -> bool {
        !self.opacity_runs.is_empty()
    }

    fn runs_mut(&mut self, target: SdfPassTarget) -> &mut Vec<SdfDrawRun> {
        match target {
            SdfPassTarget::Pre => &mut self.pre_runs,
            SdfPassTarget::Post => &mut self.post_runs,
            SdfPassTarget::Opacity => &mut self.opacity_runs,
        }
    }

    pub(super) fn push_quad_to(&mut self, target: SdfPassTarget, inst: QuadInstance) {
        let idx = self.quad_count;
        self.quad_count += 1;
        pack_quad(&mut self.quad_bytes, inst);
        let kind = if inst.extra[0] > 2.5 {
            QuadKind::Dashed
        } else {
            QuadKind::Basic
        };
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Quads {
            kind: last_kind,
            range,
        }) = runs.last_mut()
            && *last_kind == kind
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Quads {
                kind,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_shadow_to(&mut self, target: SdfPassTarget, inst: ShadowInstance) {
        let idx = self.shadow_count;
        self.shadow_count += 1;
        pack_shadow(&mut self.shadow_bytes, inst);
        let runs = self.runs_mut(target);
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

    pub(super) fn push_sprite_to(&mut self, target: SdfPassTarget, inst: SpriteInstance) {
        let idx = self.sprite_count;
        self.sprite_count += 1;
        pack_sprite(&mut self.sprite_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Sprites(range)) = runs.last_mut()
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Sprites(idx..(idx + 1)));
        }
    }

    pub(super) fn push_layer_blit_to(&mut self, target: SdfPassTarget, inst: LayerBlitInstance) {
        let idx = self.layer_blit_count;
        self.layer_blit_count += 1;
        pack_layer_blit(&mut self.layer_blit_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::LayerBlits(range)) = runs.last_mut()
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::LayerBlits(idx..(idx + 1)));
        }
    }

    pub(super) const fn total_quads(&self) -> u32 {
        self.quad_count
    }

    pub(super) const fn total_shadows(&self) -> u32 {
        self.shadow_count
    }

    pub(super) const fn total_sprites(&self) -> u32 {
        self.sprite_count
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

fn pack_sprite(out: &mut Vec<u8>, s: SpriteInstance) {
    push_vec4(out, s.origin_axis_x);
    push_vec4(out, s.axis_y_flags);
    push_vec4(out, s.uv_rect);
    push_vec4(out, s.clip_rect);
    push_vec4(out, s.color);
}

fn pack_layer_blit(out: &mut Vec<u8>, b: LayerBlitInstance) {
    push_vec4(out, b.dst_rect);
    push_vec4(out, b.uv_rect);
    push_vec4(out, b.clip_rect);
    push_vec4(out, b.params);
}

fn pack_viewport_uniform(
    tw: u32,
    th: u32,
    clear_rgba: [u8; 4],
) -> [u8; VIEWPORT_UNIFORM_SIZE as usize] {
    let mut vp_bytes = [0_u8; VIEWPORT_UNIFORM_SIZE as usize];
    let vals = [2.0 / tw as f32, 2.0 / th as f32, tw as f32, th as f32];
    for (i, v) in vals.iter().enumerate() {
        vp_bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    vp_bytes[16..20].copy_from_slice(&INTEGRAL_CAP_STEPS.to_le_bytes());
    let a = f32::from(clear_rgba[3]) / 255.0;
    let clear_pm = [
        (f32::from(clear_rgba[0]) / 255.0) * a,
        (f32::from(clear_rgba[1]) / 255.0) * a,
        (f32::from(clear_rgba[2]) / 255.0) * a,
        a,
    ];
    for (i, v) in clear_pm.iter().enumerate() {
        vp_bytes[32 + i * 4..32 + (i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    vp_bytes
}

fn create_quad_pipeline(
    device: &Device,
    layout: &PipelineLayout,
    format: TextureFormat,
    kind: QuadKind,
) -> RenderPipeline {
    let (shader_label, pipe_label, wgsl) = match kind {
        QuadKind::Basic => (
            "zenui sdf quad shader",
            "zenui sdf quad pipeline",
            WGSL_SDF_QUAD,
        ),
        QuadKind::Dashed => (
            "zenui sdf quad dashed shader",
            "zenui sdf quad dashed pipeline",
            WGSL_SDF_QUAD_DASHED,
        ),
    };
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some(shader_label),
        source: ShaderSource::Wgsl(wgsl.into()),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(pipe_label),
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

fn create_sprite_pipeline(
    device: &Device,
    layout: &PipelineLayout,
    format: TextureFormat,
) -> RenderPipeline {
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("zenui sdf sprite shader"),
        source: ShaderSource::Wgsl(WGSL_SDF_SPRITE.into()),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("zenui sdf sprite pipeline"),
        layout: Some(layout),
        vertex: VertexState {
            module: &module,
            entry_point: Some("vs_sprite"),
            buffers: &[Some(VertexBufferLayout {
                array_stride: SPRITE_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &SPRITE_ATTRS,
            })],
            compilation_options: PipelineCompilationOptions::default(),
        },
        fragment: Some(FragmentState {
            module: &module,
            entry_point: Some("fs_sprite"),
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

fn create_clear_pipeline(
    device: &Device,
    layout: &PipelineLayout,
    format: TextureFormat,
) -> RenderPipeline {
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("zenui sdf clear shader"),
        source: ShaderSource::Wgsl(WGSL_SDF_CLEAR.into()),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("zenui sdf clear pipeline"),
        layout: Some(layout),
        vertex: VertexState {
            module: &module,
            entry_point: Some("vs_clear"),
            buffers: &[],
            compilation_options: PipelineCompilationOptions::default(),
        },
        fragment: Some(FragmentState {
            module: &module,
            entry_point: Some("fs_clear"),
            targets: &[Some(ColorTargetState {
                format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            compilation_options: PipelineCompilationOptions::default(),
        }),
        primitive: PrimitiveState {
            topology: PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn create_layer_blit_pipeline(
    device: &Device,
    layout: &PipelineLayout,
    format: TextureFormat,
) -> RenderPipeline {
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("zenui sdf layer blit shader"),
        source: ShaderSource::Wgsl(WGSL_SDF_LAYER.into()),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("zenui sdf layer blit pipeline"),
        layout: Some(layout),
        vertex: VertexState {
            module: &module,
            entry_point: Some("vs_layer_blit"),
            buffers: &[Some(VertexBufferLayout {
                array_stride: LAYER_BLIT_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &LAYER_BLIT_ATTRS,
            })],
            compilation_options: PipelineCompilationOptions::default(),
        },
        fragment: Some(FragmentState {
            module: &module,
            entry_point: Some("fs_layer_blit"),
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
    atlas_bgl: BindGroupLayout,
    layer_bgl: BindGroupLayout,
    layout: PipelineLayout,
    sprite_layout: PipelineLayout,
    layer_layout: PipelineLayout,
    quad_pipeline: Option<RenderPipeline>,
    quad_dashed_pipeline: Option<RenderPipeline>,
    shadow_ring_pipeline: Option<RenderPipeline>,
    shadow_blur_pipeline: Option<RenderPipeline>,
    shadow_sharp_offset_pipeline: Option<RenderPipeline>,
    sprite_pipeline: Option<RenderPipeline>,
    clear_pipeline: Option<RenderPipeline>,
    layer_blit_pipeline: Option<RenderPipeline>,
    viewport_buffer: Buffer,
    viewport_bg: BindGroup,
    last_vp_key: (u32, u32, [u8; 4]),
    opacity_vp_buffer: Buffer,
    opacity_vp_bg: BindGroup,
    last_opacity_size: (u32, u32),
    quad_buffer: Option<Buffer>,
    quad_capacity: u64,
    shadow_buffer: Option<Buffer>,
    shadow_capacity: u64,
    sprite_buffer: Option<Buffer>,
    sprite_capacity: u64,
    layer_blit_buffer: Option<Buffer>,
    layer_blit_capacity: u64,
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
        let atlas_bgl = SdfMaskAtlas::create_bind_group_layout(device);
        let layer_bgl = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("zenui sdf layer blit bgl"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("zenui sdf pipeline layout"),
            bind_group_layouts: &[Some(&vp_bgl)],
            immediate_size: 0,
        });
        let sprite_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("zenui sdf sprite pipeline layout"),
            bind_group_layouts: &[Some(&vp_bgl), Some(&atlas_bgl)],
            immediate_size: 0,
        });
        let layer_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("zenui sdf layer blit pipeline layout"),
            bind_group_layouts: &[Some(&vp_bgl), Some(&layer_bgl)],
            immediate_size: 0,
        });
        let make_vp = |label_buf, label_bg| {
            let buffer = device.create_buffer(&BufferDescriptor {
                label: Some(label_buf),
                size: VIEWPORT_UNIFORM_SIZE,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bg = device.create_bind_group(&BindGroupDescriptor {
                label: Some(label_bg),
                layout: &vp_bgl,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: std::num::NonZeroU64::new(VIEWPORT_UNIFORM_SIZE),
                    }),
                }],
            });
            (buffer, bg)
        };
        let (viewport_buffer, viewport_bg) =
            make_vp("zenui sdf viewport ubo", "zenui sdf viewport bg");
        let (opacity_vp_buffer, opacity_vp_bg) =
            make_vp("zenui sdf opacity vp ubo", "zenui sdf opacity vp bg");

        Self {
            format,
            _vp_bgl: vp_bgl,
            atlas_bgl,
            layer_bgl,
            layout,
            sprite_layout,
            layer_layout,
            quad_pipeline: None,
            quad_dashed_pipeline: None,
            shadow_ring_pipeline: None,
            shadow_blur_pipeline: None,
            shadow_sharp_offset_pipeline: None,
            sprite_pipeline: None,
            clear_pipeline: None,
            layer_blit_pipeline: None,
            viewport_buffer,
            viewport_bg,
            last_vp_key: (0, 0, [0; 4]),
            opacity_vp_buffer,
            opacity_vp_bg,
            last_opacity_size: (0, 0),
            quad_buffer: None,
            quad_capacity: 0,
            shadow_buffer: None,
            shadow_capacity: 0,
            sprite_buffer: None,
            sprite_capacity: 0,
            layer_blit_buffer: None,
            layer_blit_capacity: 0,
        }
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    pub(super) fn atlas_bgl(&self) -> &BindGroupLayout {
        &self.atlas_bgl
    }

    pub(super) fn layer_bgl(&self) -> &BindGroupLayout {
        &self.layer_bgl
    }

    fn ensure_pipelines_for_runs(&mut self, device: &Device, runs: &[SdfDrawRun]) {
        for run in runs {
            match run {
                SdfDrawRun::Quads { kind, range } if range.start < range.end => {
                    let slot = match kind {
                        QuadKind::Basic => &mut self.quad_pipeline,
                        QuadKind::Dashed => &mut self.quad_dashed_pipeline,
                    };
                    if slot.is_none() {
                        *slot = Some(create_quad_pipeline(
                            device,
                            &self.layout,
                            self.format,
                            *kind,
                        ));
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
                SdfDrawRun::Sprites(range)
                    if range.start < range.end && self.sprite_pipeline.is_none() =>
                {
                    self.sprite_pipeline = Some(create_sprite_pipeline(
                        device,
                        &self.sprite_layout,
                        self.format,
                    ));
                }
                SdfDrawRun::LayerBlits(range)
                    if range.start < range.end && self.layer_blit_pipeline.is_none() =>
                {
                    self.layer_blit_pipeline = Some(create_layer_blit_pipeline(
                        device,
                        &self.layer_layout,
                        self.format,
                    ));
                }
                _ => {}
            }
        }
    }

    pub(super) fn ensure_clear_pipeline(&mut self, device: &Device) {
        if self.clear_pipeline.is_none() {
            self.clear_pipeline = Some(create_clear_pipeline(device, &self.layout, self.format));
        }
    }

    /// 按需编译本帧实际命中的管线并一次性上传全部 Pre/Post/Opacity 实例与视口 Uniform（稳态零缓冲重建）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn upload_frame(
        &mut self,
        device: &Device,
        queue: &Queue,
        target_tex_size: (u32, u32),
        clear_rgba: [u8; 4],
        opacity_tex_size: Option<(u32, u32)>,
        need_scissor_clear: bool,
        batches: &SdfBatchBuffers,
    ) {
        self.ensure_pipelines_for_runs(device, &batches.pre_runs);
        self.ensure_pipelines_for_runs(device, &batches.post_runs);
        self.ensure_pipelines_for_runs(device, &batches.opacity_runs);
        if need_scissor_clear {
            self.ensure_clear_pipeline(device);
        }

        let tw = target_tex_size.0.max(1);
        let th = target_tex_size.1.max(1);
        let vp_key = (tw, th, clear_rgba);
        if self.last_vp_key != vp_key {
            let vp_bytes = pack_viewport_uniform(tw, th, clear_rgba);
            queue.write_buffer(&self.viewport_buffer, 0, &vp_bytes);
            self.last_vp_key = vp_key;
        }

        if let Some((ow, oh)) = opacity_tex_size {
            let ow = ow.max(1);
            let oh = oh.max(1);
            if self.last_opacity_size != (ow, oh) {
                let vp_bytes = pack_viewport_uniform(ow, oh, [0, 0, 0, 0]);
                queue.write_buffer(&self.opacity_vp_buffer, 0, &vp_bytes);
                self.last_opacity_size = (ow, oh);
            }
        }

        upload_instance_buffer(
            device,
            queue,
            &mut self.quad_buffer,
            &mut self.quad_capacity,
            &batches.quad_bytes,
            QUAD_STRIDE * 64,
            "zenui sdf quad instances",
        );
        upload_instance_buffer(
            device,
            queue,
            &mut self.shadow_buffer,
            &mut self.shadow_capacity,
            &batches.shadow_bytes,
            SHADOW_STRIDE * 32,
            "zenui sdf shadow instances",
        );
        upload_instance_buffer(
            device,
            queue,
            &mut self.sprite_buffer,
            &mut self.sprite_capacity,
            &batches.sprite_bytes,
            SPRITE_STRIDE * 128,
            "zenui sdf sprite instances",
        );
        upload_instance_buffer(
            device,
            queue,
            &mut self.layer_blit_buffer,
            &mut self.layer_blit_capacity,
            &batches.layer_blit_bytes,
            LAYER_BLIT_STRIDE * 16,
            "zenui sdf layer blit instances",
        );
    }

    /// 录制纯 SDF 隔离不透明度组的离屏预渲染阶段（单次透明清屏 `RenderPass`）。
    pub(super) fn encode_opacity_pass(
        &self,
        encoder: &mut CommandEncoder,
        opacity_view: &TextureView,
        runs: &[SdfDrawRun],
        atlas_bg: Option<&BindGroup>,
    ) {
        if runs.is_empty() {
            return;
        }
        let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf opacity pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: opacity_view,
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
        self.record_runs_into_pass(&mut rp, &self.opacity_vp_bg, runs, atlas_bg, None);
    }

    /// 录制单阶段（Pre-Vello 或 Post-Vello）全部 SDF 绘制段进单个 `RenderPass`。
    pub(super) fn encode_runs(
        &self,
        encoder: &mut CommandEncoder,
        target_view: &TextureView,
        clear_color: Option<Color>,
        runs: &[SdfDrawRun],
        atlas_bg: Option<&BindGroup>,
        layer_bg: Option<&BindGroup>,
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
        self.record_runs_into_pass(&mut rp, &self.viewport_bg, runs, atlas_bg, layer_bg);
    }

    /// 零 `scratch` 局部提交路径：在 `persistent` 纹理上通过单次 `LoadOp::Load` `RenderPass`
    /// 逐个不相交脏矩形执行硬件裁剪清屏 + SDF 重放，杜绝脏区外像素误写或二次混合。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_runs_scissored(
        &self,
        encoder: &mut CommandEncoder,
        target_view: &TextureView,
        clear_rects: &[[u32; 4]],
        pre_runs: &[SdfDrawRun],
        post_runs: &[SdfDrawRun],
        atlas_bg: Option<&BindGroup>,
        layer_bg: Option<&BindGroup>,
    ) {
        if clear_rects.is_empty() {
            return;
        }
        let clear_pipe = self
            .clear_pipeline
            .as_ref()
            .expect("sdf clear pipeline ready");
        let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf scissored partial pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        for &[x, y, w, h] in clear_rects {
            if w == 0 || h == 0 {
                continue;
            }
            rp.set_scissor_rect(x, y, w, h);
            rp.set_pipeline(clear_pipe);
            rp.set_bind_group(0, &self.viewport_bg, &[]);
            rp.draw(0..3, 0..1);
            if !pre_runs.is_empty() {
                self.record_runs_into_pass(
                    &mut rp,
                    &self.viewport_bg,
                    pre_runs,
                    atlas_bg,
                    layer_bg,
                );
            }
            if !post_runs.is_empty() {
                self.record_runs_into_pass(
                    &mut rp,
                    &self.viewport_bg,
                    post_runs,
                    atlas_bg,
                    layer_bg,
                );
            }
        }
    }

    fn record_runs_into_pass<'a>(
        &'a self,
        rp: &mut RenderPass<'a>,
        vp_bg: &'a BindGroup,
        runs: &[SdfDrawRun],
        atlas_bg: Option<&'a BindGroup>,
        layer_bg: Option<&'a BindGroup>,
    ) {
        rp.set_bind_group(0, vp_bg, &[]);
        // `0 = None, 1 = QuadBasic, 2 = Ring, 3 = Blur, 4 = SharpOffset, 5 = Sprite, 6 = LayerBlit, 7 = QuadDashed`
        let mut active_pipe = 0_u8;
        let mut active_vb = 0_u8;
        // `0 = None, 1 = Atlas, 2 = Layer`
        let mut active_bg1 = 0_u8;
        for run in runs {
            match run {
                SdfDrawRun::Quads { kind, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let (pipe_id, pipe) = match kind {
                        QuadKind::Basic => (
                            1_u8,
                            self.quad_pipeline.as_ref().expect("quad pipeline ready"),
                        ),
                        QuadKind::Dashed => (
                            7_u8,
                            self.quad_dashed_pipeline
                                .as_ref()
                                .expect("quad dashed pipeline ready"),
                        ),
                    };
                    if active_pipe != pipe_id {
                        rp.set_pipeline(pipe);
                        active_pipe = pipe_id;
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
                SdfDrawRun::Sprites(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    if active_pipe != 5 {
                        rp.set_pipeline(
                            self.sprite_pipeline
                                .as_ref()
                                .expect("sprite pipeline ready"),
                        );
                        active_pipe = 5;
                    }
                    if active_bg1 != 1 {
                        rp.set_bind_group(1, atlas_bg.expect("atlas bind group ready"), &[]);
                        active_bg1 = 1;
                    }
                    if active_vb != 3 {
                        rp.set_vertex_buffer(
                            0,
                            self.sprite_buffer
                                .as_ref()
                                .expect("sprite buffer ready")
                                .slice(..),
                        );
                        active_vb = 3;
                    }
                    rp.draw(0..4, range.clone());
                }
                SdfDrawRun::LayerBlits(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(bg) = layer_bg else {
                        continue;
                    };
                    if active_pipe != 6 {
                        rp.set_pipeline(
                            self.layer_blit_pipeline
                                .as_ref()
                                .expect("layer blit pipeline ready"),
                        );
                        active_pipe = 6;
                    }
                    if active_bg1 != 2 {
                        rp.set_bind_group(1, bg, &[]);
                        active_bg1 = 2;
                    }
                    if active_vb != 4 {
                        rp.set_vertex_buffer(
                            0,
                            self.layer_blit_buffer
                                .as_ref()
                                .expect("layer blit buffer ready")
                                .slice(..),
                        );
                        active_vb = 4;
                    }
                    rp.draw(0..4, range.clone());
                }
            }
        }
    }
}

fn upload_instance_buffer(
    device: &Device,
    queue: &Queue,
    buf_slot: &mut Option<Buffer>,
    cap_slot: &mut u64,
    bytes: &[u8],
    min_cap: u64,
    label: &'static str,
) {
    if bytes.is_empty() {
        return;
    }
    let needed = bytes.len() as u64;
    if needed > *cap_slot || buf_slot.is_none() {
        let new_cap = needed.next_power_of_two().max(min_cap);
        *buf_slot = Some(device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size: new_cap,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        *cap_slot = new_cap;
    }
    queue.write_buffer(buf_slot.as_ref().expect("instance buffer ready"), 0, bytes);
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

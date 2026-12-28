//! Tier-0 原生 SDF 管线着色器源码、顶点布局与懒编译工厂函数（`#![forbid(unsafe_code)]`）。

use zenui_gpu::{
    BindSlotLayoutId, BlendMode, ColorTargetState, ColorWrites, PrimitiveTopology, RenderDevice,
    RenderPipelineDescriptor, RenderPipelineId, ShaderModuleDescriptor, ShaderSourcePayload,
    TextureFormat, VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};

use super::super::aot_shaders;
use super::{QuadKind, ShadowKind};

pub(super) const QUAD_STRIDE: u64 = 112;
pub(super) const SHADOW_STRIDE: u64 = 112;
pub(in crate::gpu) const SPRITE_STRIDE: u64 = 80;
pub(super) const LAYER_BLIT_STRIDE: u64 = 64;

const fn f32x4_attr(slot: u32) -> VertexAttribute {
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: (slot as u64) * 16,
        shader_location: slot,
    }
}

const QUAD_ATTRS: [VertexAttribute; 7] = [
    f32x4_attr(0),
    f32x4_attr(1),
    f32x4_attr(2),
    f32x4_attr(3),
    f32x4_attr(4),
    f32x4_attr(5),
    f32x4_attr(6),
];

const SHADOW_ATTRS: [VertexAttribute; 7] = QUAD_ATTRS;

pub(in crate::gpu) const SPRITE_ATTRS: [VertexAttribute; 5] = [
    f32x4_attr(0),
    f32x4_attr(1),
    f32x4_attr(2),
    f32x4_attr(3),
    f32x4_attr(4),
];

const LAYER_BLIT_ATTRS: [VertexAttribute; 4] =
    [f32x4_attr(0), f32x4_attr(1), f32x4_attr(2), f32x4_attr(3)];

pub(super) fn create_quad_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    format: TextureFormat,
    kind: QuadKind,
) -> RenderPipelineId {
    let (shader_label, pipe_label, shader) = match kind {
        QuadKind::Basic => (
            "zenui sdf quad shader",
            "zenui sdf quad pipeline",
            &aot_shaders::SDF_QUAD,
        ),
        QuadKind::Dashed => (
            "zenui sdf quad dashed shader",
            "zenui sdf quad dashed pipeline",
            &aot_shaders::SDF_QUAD_DASHED,
        ),
    };
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(pipe_label),
            bind_slot_layouts: &[vp_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some(shader_label),
                source: ShaderSourcePayload::Aot(shader.payload()),
                vertex_entry: Some("vs_quad"),
                fragment_entry: Some("fs_quad"),
                compute_entry: None,
                sha256: Some(shader.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: QUAD_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &QUAD_ATTRS,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("sdf quad pipeline")
}

pub(super) fn create_shadow_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    spandrel_bgl: Option<BindSlotLayoutId>,
    format: TextureFormat,
    kind: ShadowKind,
) -> RenderPipelineId {
    let (label, fs_entry, shader) = match kind {
        ShadowKind::Ring => (
            "zenui sdf shadow ring",
            "fs_shadow_ring",
            &aot_shaders::SDF_SHADOW_RING,
        ),
        ShadowKind::Blur => match spandrel_bgl {
            Some(_) => (
                "zenui sdf shadow blur spandrel lut",
                "fs_shadow_blur",
                &aot_shaders::SDF_SHADOW_BLUR_LUT,
            ),
            None => (
                "zenui sdf shadow blur spandrel gl10",
                "fs_shadow_blur",
                &aot_shaders::SDF_SHADOW_BLUR_GL10,
            ),
        },
        ShadowKind::SharpOffset => (
            "zenui sdf shadow sharp offset",
            "fs_shadow_sharp_offset",
            &aot_shaders::SDF_SHADOW_SHARP_OFFSET,
        ),
    };
    let layout_pair = [vp_bgl, spandrel_bgl.unwrap_or(vp_bgl)];
    let layouts: &[BindSlotLayoutId] = if kind == ShadowKind::Blur && spandrel_bgl.is_some() {
        &layout_pair[..2]
    } else {
        &layout_pair[..1]
    };
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(label),
            bind_slot_layouts: layouts,
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some(label),
                source: ShaderSourcePayload::Aot(shader.payload()),
                vertex_entry: Some("vs_shadow"),
                fragment_entry: Some(fs_entry),
                compute_entry: None,
                sha256: Some(shader.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: SHADOW_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &SHADOW_ATTRS,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("sdf shadow pipeline")
}

pub(super) fn create_clear_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    format: TextureFormat,
) -> RenderPipelineId {
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf clear pipeline"),
            bind_slot_layouts: &[vp_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf clear shader"),
                source: ShaderSourcePayload::Aot(aot_shaders::SDF_CLEAR.payload()),
                vertex_entry: Some("vs_clear"),
                fragment_entry: Some("fs_clear"),
                compute_entry: None,
                sha256: Some(aot_shaders::SDF_CLEAR.artifact_sha256),
            },
            vertex_buffers: &[],
            topology: PrimitiveTopology::TriangleList,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("sdf clear pipeline")
}

pub(super) fn create_layer_blit_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    layer_bgl: BindSlotLayoutId,
    format: TextureFormat,
) -> RenderPipelineId {
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf layer blit pipeline"),
            bind_slot_layouts: &[vp_bgl, layer_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf layer blit shader"),
                source: ShaderSourcePayload::Aot(aot_shaders::SDF_LAYER.payload()),
                vertex_entry: Some("vs_layer_blit"),
                fragment_entry: Some("fs_layer_blit"),
                compute_entry: None,
                sha256: Some(aot_shaders::SDF_LAYER.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: LAYER_BLIT_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &LAYER_BLIT_ATTRS,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("sdf layer blit pipeline")
}

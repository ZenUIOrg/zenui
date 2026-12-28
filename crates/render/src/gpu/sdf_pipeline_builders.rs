//! Tier-0 原生 SDF 管线着色器源码、顶点布局与懒编译工厂函数（`#![forbid(unsafe_code)]`）。

use zenui_gpu::{
    BindSlotLayoutId, BlendMode, ColorTargetState, ColorWrites, PrimitiveTopology, RenderDevice,
    RenderPipelineDescriptor, RenderPipelineId, ShaderModuleDescriptor, ShaderSourcePayload,
    TextureFormat, VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};

use super::{QuadKind, ShadowKind};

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
const WGSL_SDF_SHADOW_BLUR_LUT: &str = concat!(
    include_str!("sdf_common.wgsl"),
    r#"
@group(1) @binding(0)
var t_spandrel_lut: texture_3d<f32>;

@group(1) @binding(1)
var s_spandrel_lut: sampler;

fn spandrel_phi_eval(un: f32, vn: f32, rn: f32) -> f32 {
    if rn <= 0.0 || un <= -3.5 || un >= rn + 3.5 || vn <= -3.5 || vn >= rn + 3.5 {
        return 0.0;
    }
    if rn <= 4.0 {
        let inv_span = 1.0 / (rn + 7.0);
        let u_n = clamp((un + 3.5) * inv_span, 0.0, 1.0);
        let v_n = clamp((vn + 3.5) * inv_span, 0.0, 1.0);
        let r_n = clamp(rn * 0.25, 0.0, 1.0);
        // 半纹素中心重映射，防止端点切片边界发生 ~2.2 LSB 插值跳变。
        let uvw = vec3<f32>(
            (u_n * 95.0 + 0.5) / 96.0,
            (v_n * 95.0 + 0.5) / 96.0,
            (r_n * 31.0 + 0.5) / 32.0,
        );
        return textureSampleLevel(t_spandrel_lut, s_spandrel_lut, uvw, 0.0).r;
    }
    return spandrel_phi_gl10(un, vn, rn, false);
}
"#,
    include_str!("sdf_shadow_blur.wgsl")
);
const WGSL_SDF_SHADOW_BLUR_GL10: &str = concat!(
    include_str!("sdf_common.wgsl"),
    r#"
fn spandrel_phi_eval(un: f32, vn: f32, rn: f32) -> f32 {
    return spandrel_phi_gl10(un, vn, rn, rn <= 4.0);
}
"#,
    include_str!("sdf_shadow_blur.wgsl")
);
const WGSL_SDF_SHADOW_SHARP_OFFSET: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_shadow_sharp_offset.wgsl")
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
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(pipe_label),
            bind_slot_layouts: &[vp_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some(shader_label),
                source: ShaderSourcePayload::Wgsl(wgsl),
                vertex_entry: Some("vs_quad"),
                fragment_entry: Some("fs_quad"),
                compute_entry: None,
                sha256: None,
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
    let (label, fs_entry, wgsl) = match kind {
        ShadowKind::Ring => (
            "zenui sdf shadow ring",
            "fs_shadow_ring",
            WGSL_SDF_SHADOW_RING,
        ),
        ShadowKind::Blur => match spandrel_bgl {
            Some(_) => (
                "zenui sdf shadow blur spandrel lut",
                "fs_shadow_blur",
                WGSL_SDF_SHADOW_BLUR_LUT,
            ),
            None => (
                "zenui sdf shadow blur spandrel gl10",
                "fs_shadow_blur",
                WGSL_SDF_SHADOW_BLUR_GL10,
            ),
        },
        ShadowKind::SharpOffset => (
            "zenui sdf shadow sharp offset",
            "fs_shadow_sharp_offset",
            WGSL_SDF_SHADOW_SHARP_OFFSET,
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
                source: ShaderSourcePayload::Wgsl(wgsl),
                vertex_entry: Some("vs_shadow"),
                fragment_entry: Some(fs_entry),
                compute_entry: None,
                sha256: None,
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
                source: ShaderSourcePayload::Wgsl(WGSL_SDF_CLEAR),
                vertex_entry: Some("vs_clear"),
                fragment_entry: Some("fs_clear"),
                compute_entry: None,
                sha256: None,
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
                source: ShaderSourcePayload::Wgsl(WGSL_SDF_LAYER),
                vertex_entry: Some("vs_layer_blit"),
                fragment_entry: Some("fs_layer_blit"),
                compute_entry: None,
                sha256: None,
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

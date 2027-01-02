//! Tier-0 原生 SDF 管线着色器源码、顶点布局与懒编译工厂函数（`#![forbid(unsafe_code)]`）。

use zenui_gpu::{
    BindSlotLayoutId, BlendMode, BufferDescriptor, BufferId, BufferUsages, ClearColor,
    ColorTargetState, ColorWrites, DepthStencilState, PrimitiveTopology, RenderDevice,
    RenderPipelineDescriptor, RenderPipelineId, ShaderModuleDescriptor, ShaderSourcePayload,
    TextureFormat, VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};

use super::super::aot_shaders;
use super::super::atlas_pool::AtlasPageKind;
use super::super::sdf_image::{
    create_image_pipeline_with_depth, create_lcd_text_pipeline_with_depth,
    create_sprite_pipeline_with_depth,
};
use super::super::sdf_quad_affine::create_affine_quad_pipeline_with_depth;
#[cfg(feature = "slug-text")]
use super::super::slug_text::create_slug_text_pipeline_with_depth;
use super::{
    LayerBlitInstance, QuadInstance, QuadKind, SdfDrawRun, ShadowInstance, ShadowKind,
    SpriteInstance,
};

pub(in crate::gpu) const QUAD_STRIDE: u64 = 144;
pub(super) const SHADOW_STRIDE: u64 = 128;
pub(in crate::gpu) const SPRITE_STRIDE: u64 = 96;
pub(super) const LAYER_BLIT_STRIDE: u64 = 64;

const fn f32x4_attr(slot: u32) -> VertexAttribute {
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: (slot as u64) * 16,
        shader_location: slot,
    }
}

const fn u32x4_attr(slot: u32) -> VertexAttribute {
    VertexAttribute {
        format: VertexFormat::Uint32x4,
        offset: (slot as u64) * 16,
        shader_location: slot,
    }
}

const QUAD_ATTRS: [VertexAttribute; 9] = [
    f32x4_attr(0),
    f32x4_attr(1),
    f32x4_attr(2),
    f32x4_attr(3),
    f32x4_attr(4),
    f32x4_attr(5),
    f32x4_attr(6),
    f32x4_attr(7),
    u32x4_attr(8),
];

#[cfg(feature = "shadows")]
const SHADOW_ATTRS: [VertexAttribute; 8] = [
    f32x4_attr(0),
    f32x4_attr(1),
    f32x4_attr(2),
    f32x4_attr(3),
    f32x4_attr(4),
    f32x4_attr(5),
    f32x4_attr(6),
    u32x4_attr(7),
];

pub(in crate::gpu) const SPRITE_ATTRS: [VertexAttribute; 6] = [
    f32x4_attr(0),
    f32x4_attr(1),
    f32x4_attr(2),
    f32x4_attr(3),
    f32x4_attr(4),
    u32x4_attr(5),
];

const LAYER_BLIT_ATTRS: [VertexAttribute; 4] =
    [f32x4_attr(0), f32x4_attr(1), f32x4_attr(2), f32x4_attr(3)];

pub(in crate::gpu) fn create_quad_pipeline_with_depth(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    format: TextureFormat,
    kind: QuadKind,
    depth_stencil: Option<DepthStencilState>,
) -> RenderPipelineId {
    let (shader_label, pipe_label, shader) = match kind {
        QuadKind::Basic => (
            "zenui sdf quad shader",
            "zenui sdf quad pipeline",
            &aot_shaders::SDF_QUAD,
        ),
        #[cfg(feature = "dashed-borders")]
        QuadKind::Dashed => (
            "zenui sdf quad dashed shader",
            "zenui sdf quad dashed pipeline",
            &aot_shaders::SDF_QUAD_DASHED,
        ),
        #[cfg(not(feature = "dashed-borders"))]
        QuadKind::Dashed => unreachable!("dashed borders require `zenui-render/dashed-borders`"),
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
            depth_stencil,
        })
        .expect("sdf quad pipeline")
}

#[cfg(feature = "shadows")]
pub(in crate::gpu) fn create_shadow_pipeline_with_depth(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    spandrel_bgl: Option<BindSlotLayoutId>,
    format: TextureFormat,
    kind: ShadowKind,
    depth_stencil: Option<DepthStencilState>,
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
            #[cfg(any(not(target_os = "windows"), feature = "shadow-blur-gl10"))]
            None => (
                "zenui sdf shadow blur spandrel gl10",
                "fs_shadow_blur",
                &aot_shaders::SDF_SHADOW_BLUR_GL10,
            ),
            #[cfg(all(target_os = "windows", not(feature = "shadow-blur-gl10")))]
            None => unreachable!(
                "Windows D3D12 Tier-2 guarantees Spandrel 3D LUT support; enable `zenui-render/shadow-blur-gl10` for GL10 fallback"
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
            depth_stencil,
        })
        .expect("sdf shadow pipeline")
}

pub(in crate::gpu) fn create_clear_pipeline(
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

pub(in crate::gpu) fn create_layer_blit_pipeline_with_depth(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    layer_bgl: BindSlotLayoutId,
    format: TextureFormat,
    depth_stencil: Option<DepthStencilState>,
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
            depth_stencil,
        })
        .expect("sdf layer blit pipeline")
}

#[inline]
fn push_vec4(out: &mut Vec<u8>, v: [f32; 4]) {
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
}

#[inline]
fn push_uvec4(out: &mut Vec<u8>, v: [u32; 4]) {
    for u in v {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

pub(super) fn pack_quad(out: &mut Vec<u8>, q: QuadInstance) {
    push_vec4(out, q.bounds);
    push_vec4(out, q.clip_rect);
    push_vec4(out, q.radii);
    push_vec4(out, q.border_widths);
    push_vec4(out, q.bg_color);
    push_vec4(out, q.border_or_bg2);
    push_vec4(out, q.extra);
    push_vec4(out, q.radii_y);
    push_uvec4(out, q.shape_clip);
}

pub(super) fn pack_shadow(out: &mut Vec<u8>, s: ShadowInstance) {
    push_vec4(out, s.shadow_bounds);
    push_vec4(out, s.clip_rect);
    push_vec4(out, s.cutout_bounds);
    push_vec4(out, s.cutout_radii);
    push_vec4(out, s.color);
    push_vec4(out, s.params);
    push_vec4(out, s.shadow_radii);
    push_uvec4(out, s.clip_chain);
}

pub(in crate::gpu) fn pack_sprite(out: &mut Vec<u8>, s: SpriteInstance) {
    push_vec4(out, s.origin_axis_x);
    push_vec4(out, s.axis_y_flags);
    push_vec4(out, s.uv_rect);
    push_vec4(out, s.clip_rect);
    push_vec4(out, s.color);
    push_uvec4(out, s.clip_chain);
}

pub(super) fn pack_layer_blit(out: &mut Vec<u8>, b: LayerBlitInstance) {
    push_vec4(out, b.dst_rect);
    push_vec4(out, b.uv_rect);
    push_vec4(out, b.clip_rect);
    push_vec4(out, b.params);
}

/// 精确 IEC 61966-2-1 sRGB `[0..255]` -> 线性 `[0..1]` 转换（供 `Rgba16Float` 扩展线性轨使用）。
#[inline]
pub(in crate::gpu) fn srgb_u8_to_linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// 将 8-bit 直通 sRGB RGBA 转换为目标轨浮点颜色（`Rgba16Float` 执行精确 sRGB -> 线性转换）。
#[inline]
pub(in crate::gpu) fn rgba_to_target_f32(rgba: [u8; 4], is_linear_fp16: bool) -> [f32; 4] {
    let a = f32::from(rgba[3]) / 255.0;
    if is_linear_fp16 {
        [
            srgb_u8_to_linear(rgba[0]),
            srgb_u8_to_linear(rgba[1]),
            srgb_u8_to_linear(rgba[2]),
            a,
        ]
    } else {
        [
            f32::from(rgba[0]) / 255.0,
            f32::from(rgba[1]) / 255.0,
            f32::from(rgba[2]) / 255.0,
            a,
        ]
    }
}

/// 将直通 sRGB `[f32; 4]` 的 RGB 通道原地转换为精确 IEC 61966-2-1 线性光强（Alpha 不变）。
#[inline]
pub(in crate::gpu) fn linearize_srgb_rgb_in_place(rgba: &mut [f32; 4]) {
    for c in &mut rgba[..3] {
        let s = c.clamp(0.0, 1.0);
        *c = if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        };
    }
}

pub(super) fn upload_instance_buffer(
    device: &impl RenderDevice,
    buf_slot: &mut Option<BufferId>,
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
        if let Some(old) = buf_slot.take() {
            device.destroy_buffer(old);
        }
        *buf_slot = Some(
            device
                .create_buffer(&BufferDescriptor {
                    label: Some(label),
                    size: new_cap,
                    usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                })
                .expect("sdf instance buffer"),
        );
        *cap_slot = new_cap;
    }
    device
        .write_buffer(buf_slot.expect("instance buffer ready"), 0, bytes)
        .expect("sdf instance upload");
}

/// 将 8-bit 直通（非预乘）RGBA 字节转换为目标格式对应的预乘 [`ClearColor`]。
pub(in crate::gpu) fn premul_clear_color_for_format(
    rgba: [u8; 4],
    format: TextureFormat,
) -> ClearColor {
    if format == TextureFormat::Rgba16Float {
        let lin = rgba_to_target_f32(rgba, true);
        let a = f64::from(lin[3]);
        ClearColor {
            r: f64::from(lin[0]) * a,
            g: f64::from(lin[1]) * a,
            b: f64::from(lin[2]) * a,
            a,
        }
    } else {
        ClearColor::from_straight_rgba8(rgba)
    }
}

/// 批量并行编译（`std::thread::scope`）识别的 Tier-0 SDF 管线种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::gpu) enum SdfPipelineKind {
    QuadBasic,
    QuadDashed,
    AffineQuad,
    ShadowRing,
    ShadowBlur,
    ShadowSharpOffset,
    Sprite,
    LcdText,
    Image,
    Slug,
    LayerBlit,
}

/// 批量创建 SDF 管线所需的只读绑定布局与目标格式上下文。
#[derive(Clone, Copy)]
pub(in crate::gpu) struct SdfPipelineBuildCtx {
    pub(in crate::gpu) vp_bgl: BindSlotLayoutId,
    pub(in crate::gpu) atlas_bgl: BindSlotLayoutId,
    pub(in crate::gpu) image_bgl: BindSlotLayoutId,
    #[cfg_attr(not(feature = "slug-text"), allow(dead_code))]
    pub(in crate::gpu) slug_bgl: BindSlotLayoutId,
    pub(in crate::gpu) layer_bgl: BindSlotLayoutId,
    #[cfg_attr(not(feature = "shadows"), allow(dead_code))]
    pub(in crate::gpu) spandrel_bgl: Option<BindSlotLayoutId>,
    pub(in crate::gpu) format: TextureFormat,
    pub(in crate::gpu) depth_stencil: Option<DepthStencilState>,
}

fn build_one_sdf_pipeline(
    device: &impl RenderDevice,
    ctx: &SdfPipelineBuildCtx,
    kind: SdfPipelineKind,
) -> Option<RenderPipelineId> {
    match kind {
        SdfPipelineKind::QuadBasic => Some(create_quad_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.format,
            QuadKind::Basic,
            ctx.depth_stencil,
        )),
        #[cfg(feature = "dashed-borders")]
        SdfPipelineKind::QuadDashed => Some(create_quad_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.format,
            QuadKind::Dashed,
            ctx.depth_stencil,
        )),
        #[cfg(not(feature = "dashed-borders"))]
        SdfPipelineKind::QuadDashed => None,
        SdfPipelineKind::AffineQuad => Some(create_affine_quad_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.format,
            ctx.depth_stencil,
        )),
        #[cfg(feature = "shadows")]
        SdfPipelineKind::ShadowRing => Some(create_shadow_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            None,
            ctx.format,
            ShadowKind::Ring,
            ctx.depth_stencil,
        )),
        #[cfg(feature = "shadows")]
        SdfPipelineKind::ShadowBlur => Some(create_shadow_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.spandrel_bgl,
            ctx.format,
            ShadowKind::Blur,
            ctx.depth_stencil,
        )),
        #[cfg(feature = "shadows")]
        SdfPipelineKind::ShadowSharpOffset => Some(create_shadow_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            None,
            ctx.format,
            ShadowKind::SharpOffset,
            ctx.depth_stencil,
        )),
        #[cfg(not(feature = "shadows"))]
        SdfPipelineKind::ShadowRing
        | SdfPipelineKind::ShadowBlur
        | SdfPipelineKind::ShadowSharpOffset => None,
        SdfPipelineKind::Sprite => Some(create_sprite_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.atlas_bgl,
            ctx.format,
            &SPRITE_ATTRS,
            SPRITE_STRIDE,
            ctx.depth_stencil,
        )),
        SdfPipelineKind::LcdText => create_lcd_text_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.atlas_bgl,
            ctx.format,
            &SPRITE_ATTRS,
            SPRITE_STRIDE,
            ctx.depth_stencil,
        ),
        SdfPipelineKind::Image => Some(create_image_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.image_bgl,
            ctx.format,
            ctx.depth_stencil,
        )),
        #[cfg(feature = "slug-text")]
        SdfPipelineKind::Slug => Some(create_slug_text_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.slug_bgl,
            ctx.format,
            ctx.depth_stencil,
        )),
        #[cfg(not(feature = "slug-text"))]
        SdfPipelineKind::Slug => None,
        SdfPipelineKind::LayerBlit => Some(create_layer_blit_pipeline_with_depth(
            device,
            ctx.vp_bgl,
            ctx.layer_bgl,
            ctx.format,
            ctx.depth_stencil,
        )),
    }
}

/// 扫描本帧绘制 run 列表，去重收集缺失管线并上报是否需要 Spandrel 3D LUT / LCD 双源管线。
pub(in crate::gpu) fn collect_missing_sdf_pipelines<'a>(
    runs: impl IntoIterator<Item = &'a SdfDrawRun>,
    is_ready_or_skipped: impl Fn(SdfPipelineKind) -> bool,
) -> (Vec<SdfPipelineKind>, bool, bool) {
    let mut missing = Vec::new();
    let mut need_spandrel_lut = false;
    let mut need_lcd = false;
    let mut push = |kind: SdfPipelineKind| {
        if !is_ready_or_skipped(kind) && !missing.contains(&kind) {
            missing.push(kind);
        }
    };
    for run in runs {
        match run {
            SdfDrawRun::Quads { kind, range } if range.start < range.end => match kind {
                QuadKind::Basic => push(SdfPipelineKind::QuadBasic),
                QuadKind::Dashed => push(SdfPipelineKind::QuadDashed),
            },
            SdfDrawRun::AffineQuads(range) if range.start < range.end => {
                push(SdfPipelineKind::AffineQuad);
            }
            SdfDrawRun::Shadows { kind, range } if range.start < range.end => match kind {
                ShadowKind::Ring => push(SdfPipelineKind::ShadowRing),
                ShadowKind::Blur => {
                    need_spandrel_lut = true;
                    push(SdfPipelineKind::ShadowBlur);
                }
                ShadowKind::SharpOffset => push(SdfPipelineKind::ShadowSharpOffset),
            },
            SdfDrawRun::Sprites {
                page_kind, range, ..
            } if range.start < range.end => {
                if *page_kind == AtlasPageKind::LcdRgba8 {
                    need_lcd = true;
                    push(SdfPipelineKind::LcdText);
                } else {
                    push(SdfPipelineKind::Sprite);
                }
            }
            SdfDrawRun::Images { range, .. } if range.start < range.end => {
                push(SdfPipelineKind::Image);
            }
            SdfDrawRun::SlugTexts(range) if range.start < range.end => {
                push(SdfPipelineKind::Slug);
            }
            SdfDrawRun::LayerBlits(range) if range.start < range.end => {
                push(SdfPipelineKind::LayerBlit);
            }
            _ => {}
        }
    }
    (missing, need_spandrel_lut, need_lcd)
}

/// 按去重后的缺失管线列表批量编译：0/1 项走当前线程零线程开销，>= 2 项通过 `std::thread::scope`
/// 多核并行编译（首项留在调用线程减少一次线程创建），显著缩短冷启动首帧 PSO 编译时延。
pub(in crate::gpu) fn build_sdf_pipelines_batch<D: RenderDevice + Sync>(
    device: &D,
    ctx: &SdfPipelineBuildCtx,
    missing: &[SdfPipelineKind],
) -> Vec<(SdfPipelineKind, Option<RenderPipelineId>)> {
    match missing {
        [] => Vec::new(),
        [only] => vec![(*only, build_one_sdf_pipeline(device, ctx, *only))],
        [first, rest @ ..] => std::thread::scope(|scope| {
            let handles: Vec<_> = rest
                .iter()
                .map(|&kind| scope.spawn(move || (kind, build_one_sdf_pipeline(device, ctx, kind))))
                .collect();
            let first_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (*first, build_one_sdf_pipeline(device, ctx, *first))
            }));
            let mut results = Vec::with_capacity(missing.len());
            let mut first_panic = None;
            match first_res {
                Ok(entry) => results.push(entry),
                Err(payload) => first_panic = Some(payload),
            }
            for handle in handles {
                match handle.join() {
                    Ok(entry) => results.push(entry),
                    Err(payload) => {
                        if first_panic.is_none() {
                            first_panic = Some(payload);
                        }
                    }
                }
            }
            if let Some(payload) = first_panic {
                for (_, pid) in results {
                    if let Some(id) = pid {
                        device.destroy_render_pipeline(id);
                    }
                }
                std::panic::resume_unwind(payload);
            }
            results
        }),
    }
}

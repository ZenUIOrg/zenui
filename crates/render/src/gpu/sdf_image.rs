//! 原生 `sdf_image` 2D 图像/外部纹理管线与双源混合 `sdf_lcd_text` 管线构建器（`#![forbid(unsafe_code)]`）。
//!
//! - [`ImageInstance`]：144 B 顶点实例数据 + `texture_id` 句柄，支持 `object-fit`、四角精确解析圆角裁剪、
//!   `source_crop` 半纹素夹紧、全部 [`ExternalAlphaMode`] 与 [`ExternalOrientation`]；
//! - [`create_image_pipeline`] 与 [`create_lcd_text_pipeline`] 均复用 `SdfMaskAtlas` 的 `@group(1)` 静态槽位布局
//!   与共享 `(nearest, linear)` 采样器，零额外布局与采样器开销。

use std::collections::{HashMap, HashSet};

use vello_common::kurbo::Rect as KurboRect;
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferUsages, ClearColor, ColorAttachment,
    ColorSpace, ColorTargetState, ColorWrites, CommandRecorder, Extent3d, ExternalAlphaMode,
    ExternalOrientation, ExternalSyncKind, ExternalTextureDesc, ExternalTextureHandle, LoadOp,
    Origin3d, PrimitiveTopology, RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor,
    RenderPipelineId, SamplerId, ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, SubpixelLayout, SurfaceLease,
    TargetOpacityClass, TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureDimension,
    TextureFormat, TextureId as GpuTextureId, TextureUsages, TextureViewDescriptor, TextureViewId,
    VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};
use zenui_style::cascade::ImageRenderingVal;

use super::PlatformDevice;
use super::aot_shaders;
use super::atlas_pool::SharedAtlasSamplers;
use super::clip_chain::{
    ClipChainArena, ClipChainNode, build_pruned_clip_chain, tier0_phys_radii_and_p,
};
use super::mip_downsample::MipDownsampleState;
use super::sdf_atlas::{AtlasSlot, SdfMaskAtlas};
use super::sdf_foreground::ForegroundPrim;
use super::sdf_pipeline::{QuadInstance, SpriteInstance, rgba_to_target_f32};
use super::sdf_planner::intersect_rect4;
use super::{ImageTextureStats, RenderError, RenderPalette};
use crate::icon::{ICON_DESIGN_SIZE, IconElement};
use crate::image::{ImageAsset, ImageElement, ImageHandle};
use crate::paint::superellipse::pack_corner_p_pair;
use crate::paint::{CornerRadii, PaintFrame};
use crate::scene::{PaintVisuals, ResolvedStyle};

/// 图像纹理常驻缓存上限；超出时按最近最少使用驱逐非本帧纹理，避免长生命周期图片流泄漏显存。
const MAX_RESIDENT_IMAGE_TEXTURES: usize = 512;

pub(super) const IMAGE_STRIDE: u64 = 144;

const IMAGE_ATTRS: [VertexAttribute; 9] = [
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
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 112,
        shader_location: 7,
    },
    VertexAttribute {
        format: VertexFormat::Uint32x4,
        offset: 128,
        shader_location: 8,
    },
];

/// 单个原生 2D 图像 / 外部纹理实例（144 B 顶点数据 + 图像资源键）。
#[derive(Clone, Copy, Debug)]
pub(super) struct ImageInstance {
    /// 指向 `GpuRenderer::images` 中的图像内容身份 ID（用于绑定 `@group(1)`）。
    pub(super) texture_id: u64,
    /// 可见绘制几何框 `[x0, y0, x1, y1]`（`intersect(dest, content)`，物理像素）。
    pub(super) bounds: [f32; 4],
    /// 外部轴对齐物理裁剪盒 `[cx0, cy0, cx1, cy1]`。
    pub(super) clip_rect: [f32; 4],
    /// 内容盒物理边界 `[bx0, by0, bx1, by1]`（四角精确解析圆角裁剪框）。
    pub(super) content_bounds: [f32; 4],
    /// 四角水平物理圆角半径 `[tl, tr, br, bl]`。
    pub(super) radii: [f32; 4],
    /// 映射至 `bounds` 的归一化源 UV `[u0, v0, u1, v1]`。
    pub(super) uv_rect: [f32; 4],
    /// `[use_linear, alpha_mode, orientation, opacity]`。
    pub(super) params: [f32; 4],
    /// 半纹素 UV 夹紧边界 `[min_u, min_v, max_u, max_v]`。
    pub(super) uv_clamp: [f32; 4],
    /// 四角垂直物理圆角半径 `[tl, tr, br, bl]`。
    pub(super) radii_y: [f32; 4],
    /// `[clip_chain_start, clip_chain_count, pack_p(tl, tr), pack_p(br, bl)]`。
    pub(super) shape_clip: [u32; 4],
}

/// 按 CSS Borders 3 规则对四角圆角做等比防重叠夹紧，满足 `sdf_common.wgsl::shape_box_area` 互不相交前提。
fn clamp_box_radii(w: f32, h: f32, r: [f32; 4]) -> [f32; 4] {
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return [0.0; 4];
    }
    let w64 = f64::from(w);
    let h64 = f64::from(h);
    let r64 = r.map(f64::from);
    let mut f = 1.0_f64;
    let pairs = [
        (r64[0] + r64[1], w64),
        (r64[3] + r64[2], w64),
        (r64[0] + r64[3], h64),
        (r64[1] + r64[2], h64),
    ];
    for (sum, side) in pairs {
        if sum > side && sum > 0.0 {
            f = f.min(side / sum);
        }
    }
    [
        (r64[0] * f) as f32,
        (r64[1] * f) as f32,
        (r64[2] * f) as f32,
        (r64[3] * f) as f32,
    ]
}

#[inline]
pub(super) const fn encode_alpha_mode(mode: ExternalAlphaMode) -> f32 {
    match mode {
        ExternalAlphaMode::Premultiplied => 0.0,
        ExternalAlphaMode::Straight => 1.0,
        ExternalAlphaMode::Opaque => 2.0,
    }
}

#[inline]
pub(super) const fn encode_orientation(orientation: ExternalOrientation) -> f32 {
    match orientation {
        ExternalOrientation::TopLeft => 0.0,
        ExternalOrientation::BottomLeft => 1.0,
        ExternalOrientation::Rotate90 => 2.0,
        ExternalOrientation::Rotate180 => 3.0,
        ExternalOrientation::Rotate270 => 4.0,
    }
}

/// 根据外部纹理尺寸与可选 `source_crop` 计算归一化 `uv_rect` 与防渗色半纹素 `uv_clamp`。
pub(super) fn external_uv_and_clamp(
    tex_w: u32,
    tex_h: u32,
    source_crop: Option<zenui_gpu::RectU32>,
) -> ([f32; 4], [f32; 4]) {
    let tw = tex_w.max(1) as f32;
    let th = tex_h.max(1) as f32;
    let Some(crop) = source_crop else {
        return ([0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
    };
    let cx0 = crop.x as f32;
    let cy0 = crop.y as f32;
    let cx1 = crop.x.saturating_add(crop.width).min(tex_w) as f32;
    let cy1 = crop.y.saturating_add(crop.height).min(tex_h) as f32;
    let uv = [cx0 / tw, cy0 / th, cx1 / tw, cy1 / th];
    let min_u = ((cx0 + 0.5) / tw).min((cx1 - 0.5) / tw).clamp(0.0, 1.0);
    let max_u = ((cx1 - 0.5) / tw).max(min_u).clamp(0.0, 1.0);
    let min_v = ((cy0 + 0.5) / th).min((cy1 - 0.5) / th).clamp(0.0, 1.0);
    let max_v = ((cy1 - 0.5) / th).max(min_v).clamp(0.0, 1.0);
    (uv, [min_u, min_v, max_u, max_v])
}

pub(super) fn pack_image(out: &mut Vec<u8>, img: ImageInstance) {
    for v in [
        img.bounds,
        img.clip_rect,
        img.content_bounds,
        img.radii,
        img.uv_rect,
        img.params,
        img.uv_clamp,
        img.radii_y,
    ] {
        for f in v {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    for u in img.shape_clip {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

/// 创建 2D 图像/外部表面专用 4 槽位静态绑定布局（`t_image` + `s_nearest` + `s_linear` + `s_trilinear`），
/// 供 `sdf_image`、`ExternalSurfaceRegistry` 与 `sparse_strips_image` 共用，保持 `atlas_bgl` 仍为 3 槽位。
pub(super) fn create_image_bind_group_layout(device: &impl RenderDevice) -> BindSlotLayoutId {
    device
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("zenui sdf image bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: true },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Sampler,
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Sampler,
                },
                StaticBindSlotEntry {
                    binding: 3,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Sampler,
                },
            ],
        })
        .expect("sdf image bgl")
}

pub(super) fn create_image_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    image_bgl: BindSlotLayoutId,
    format: TextureFormat,
) -> RenderPipelineId {
    create_image_pipeline_with_depth(device, vp_bgl, image_bgl, format, None)
}

pub(super) fn create_image_pipeline_with_depth(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    image_bgl: BindSlotLayoutId,
    format: TextureFormat,
    depth_stencil: Option<zenui_gpu::DepthStencilState>,
) -> RenderPipelineId {
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf image pipeline"),
            bind_slot_layouts: &[vp_bgl, image_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf image shader"),
                source: ShaderSourcePayload::Aot(aot_shaders::SDF_IMAGE.payload()),
                vertex_entry: Some("vs_image"),
                fragment_entry: Some("fs_image"),
                compute_entry: None,
                sha256: Some(aot_shaders::SDF_IMAGE.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: IMAGE_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &IMAGE_ATTRS,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil,
        })
        .expect("sdf image pipeline")
}

/// 创建多页 `MaskR8`/`ColorRgba8` 字形与图标精灵管线（复用 `@group(1)` `atlas_bgl`）。
pub(super) fn create_sprite_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    atlas_bgl: BindSlotLayoutId,
    format: TextureFormat,
    sprite_attrs: &[VertexAttribute],
    sprite_stride: u64,
) -> RenderPipelineId {
    create_sprite_pipeline_with_depth(
        device,
        vp_bgl,
        atlas_bgl,
        format,
        sprite_attrs,
        sprite_stride,
        None,
    )
}

pub(super) fn create_sprite_pipeline_with_depth(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    atlas_bgl: BindSlotLayoutId,
    format: TextureFormat,
    sprite_attrs: &[VertexAttribute],
    sprite_stride: u64,
    depth_stencil: Option<zenui_gpu::DepthStencilState>,
) -> RenderPipelineId {
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf sprite pipeline"),
            bind_slot_layouts: &[vp_bgl, atlas_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf sprite shader"),
                source: ShaderSourcePayload::Aot(aot_shaders::SDF_SPRITE.payload()),
                vertex_entry: Some("vs_sprite"),
                fragment_entry: Some("fs_sprite"),
                compute_entry: None,
                sha256: Some(aot_shaders::SDF_SPRITE.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: sprite_stride,
                step_mode: VertexStepMode::Instance,
                attributes: sprite_attrs,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil,
        })
        .expect("sdf sprite pipeline")
}

/// 静态门控创建双源混合 LCD 亚像素文本管线；设备不支持 `dual_source_blending` 时返回 `None`。
pub(super) fn create_lcd_text_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    atlas_bgl: BindSlotLayoutId,
    format: TextureFormat,
    sprite_attrs: &[VertexAttribute],
    sprite_stride: u64,
) -> Option<RenderPipelineId> {
    create_lcd_text_pipeline_with_depth(
        device,
        vp_bgl,
        atlas_bgl,
        format,
        sprite_attrs,
        sprite_stride,
        None,
    )
}

pub(super) fn create_lcd_text_pipeline_with_depth(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    atlas_bgl: BindSlotLayoutId,
    format: TextureFormat,
    sprite_attrs: &[VertexAttribute],
    sprite_stride: u64,
    depth_stencil: Option<zenui_gpu::DepthStencilState>,
) -> Option<RenderPipelineId> {
    if !device.capabilities().dual_source_blending {
        return None;
    }
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf lcd dual-source text pipeline"),
            bind_slot_layouts: &[vp_bgl, atlas_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf lcd dual-source text shader"),
                source: ShaderSourcePayload::Aot(aot_shaders::SDF_LCD_TEXT.payload()),
                vertex_entry: Some("vs_lcd_text"),
                fragment_entry: Some("fs_lcd_text"),
                compute_entry: None,
                sha256: Some(aot_shaders::SDF_LCD_TEXT.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: sprite_stride,
                step_mode: VertexStepMode::Instance,
                attributes: sprite_attrs,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::DualSourceLcd,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil,
        })
        .ok()
}

/// 判断外部纹理采样得到的 RGB 值是否已在线性光强空间（硬件 sRGB 格式采样自动解码、浮点格式或线性色域）。
#[inline]
pub(super) fn external_source_is_linear(desc: ExternalTextureDesc) -> bool {
    desc.format.is_srgb()
        || desc.format.is_float()
        || matches!(
            desc.color_space,
            ColorSpace::LinearScRgb | ColorSpace::LinearEdr
        )
}

/// 校验外部表面纹理格式是否为原生 `sdf_image` 管线支持的可采样颜色格式。
pub(super) fn validate_external_surface_format(
    format: TextureFormat,
) -> Result<(), zenui_gpu::GpuError> {
    if !matches!(
        format,
        TextureFormat::Rgba8Unorm
            | TextureFormat::Bgra8Unorm
            | TextureFormat::Bgra8UnormSrgb
            | TextureFormat::Rgba16Float
            | TextureFormat::Rgb10a2Unorm
            | TextureFormat::R8Unorm
            | TextureFormat::R16Float
    ) {
        return Err(zenui_gpu::GpuError::ExternalSurfaceInvalid {
            message: format!("external surface format {format:?} is not a filterable color format"),
        });
    }
    Ok(())
}

/// 校验外部表面输入色彩空间是否受原生 `sdf_image` 采样管线支持。
///
/// 当前原生路径支持 `LegacySrgb8`、`LinearScRgb` 与 `LinearEdr`；`ColorSpace::PqBt2020` 需要
/// 独立的 ST 2084 PQ EOTF 与 BT.2020 → BT.709 矩阵转换，未支持前显式拒收而非误按 sRGB 解码。
pub(super) fn validate_external_surface_color_space(
    color_space: ColorSpace,
) -> Result<(), zenui_gpu::GpuError> {
    if matches!(color_space, ColorSpace::PqBt2020) {
        return Err(zenui_gpu::GpuError::ExternalSurfaceInvalid {
            message: String::from(
                "ColorSpace::PqBt2020 external surface input decoding is not supported; use LegacySrgb8, LinearScRgb, or LinearEdr",
            ),
        });
    }
    Ok(())
}

/// 校验外部 [`SurfaceLease`]（设备纪元、同适配器 LUID、色彩空间、非自别名、共享围栏与 `source_crop`）
/// 并经原生 `sdf_image` 管线合成至目标。
///
/// 外部租约绝不进入瞬态别名堆；本函数在完成录制后由调用方销毁临时单次绑定组与实例缓冲，
/// 并在 `CommandBuffer` 消费完之后保证 `LiveResourceCounts` 零泄漏。
#[allow(clippy::too_many_arguments)]
pub(super) fn encode_external_surface_lease_draw(
    device: &PlatformDevice,
    vp_bg: BindGroupId,
    image_bgl: BindSlotLayoutId,
    samplers: &SharedAtlasSamplers,
    image_pipeline: RenderPipelineId,
    lease: &SurfaceLease,
    dst_rect: [f32; 4],
    radii: [f32; 4],
    opacity: f32,
    use_linear: bool,
    target_view: TextureViewId,
    target_size: (u32, u32),
    clear_color: Option<ClearColor>,
    recorder: &mut impl CommandRecorder,
) -> Result<(BindGroupId, zenui_gpu::BufferId), RenderError> {
    if !(dst_rect.iter().all(|v| v.is_finite())
        && radii.iter().all(|v| v.is_finite() && *v >= 0.0)
        && opacity.is_finite())
    {
        return Err(RenderError::Render {
            message: String::from("external surface lease draw parameters must be finite"),
        });
    }
    validate_external_surface_format(lease.desc().format).map_err(|e| RenderError::Render {
        message: e.to_string(),
    })?;
    validate_external_surface_color_space(lease.desc().color_space).map_err(|e| {
        RenderError::Render {
            message: e.to_string(),
        }
    })?;
    lease
        .validate_for_consume(device.epoch(), device.adapter_luid())
        .map_err(|e| RenderError::Render {
            message: e.to_string(),
        })?;
    let (ext_view, reg_desc) =
        device
            .external_texture_view(lease.handle())
            .map_err(|e| RenderError::Render {
                message: e.to_string(),
            })?;
    if ext_view == target_view {
        return Err(RenderError::Render {
            message: String::from("external surface cannot alias its own render target view"),
        });
    }
    let desc = lease.desc();
    if desc != reg_desc {
        return Err(RenderError::Render {
            message: String::from("surface lease descriptor diverged from registered view"),
        });
    }
    let view_mips = device.texture_view_mip_levels(ext_view).unwrap_or(1);
    if desc.source_crop.is_some() && view_mips > 1 {
        return Err(RenderError::Render {
            message: String::from(
                "cropped external surface view must target a single mip level to prevent mip bleed",
            ),
        });
    }
    if let ExternalSyncKind::SharedFence { value } = desc.sync
        && value > 0
    {
        let ready = device
            .wait_fence(value, super::external_surface::EXTERNAL_FENCE_TIMEOUT_MS)
            .map_err(|e| RenderError::Render {
                message: e.to_string(),
            })?;
        if !ready {
            return Err(RenderError::Render {
                message: format!("external surface shared fence {value} timed out"),
            });
        }
    }
    let w = (dst_rect[2] - dst_rect[0]).max(0.0);
    let h = (dst_rect[3] - dst_rect[1]).max(0.0);
    let clamped_radii = clamp_box_radii(w, h, radii);
    let (uv_rect, uv_clamp) = external_uv_and_clamp(desc.width, desc.height, desc.source_crop);
    let p_arr = clamped_radii.map(|r| if r > 1e-6 { 2.0_f32 } else { 0.0_f32 });
    let filter_mode = if !use_linear {
        0.0
    } else if desc.source_crop.is_some() || view_mips <= 1 {
        1.0
    } else {
        2.0
    };
    let inst = ImageInstance {
        texture_id: lease.handle().id(),
        bounds: dst_rect,
        clip_rect: [0.0, 0.0, target_size.0 as f32, target_size.1 as f32],
        content_bounds: dst_rect,
        radii: clamped_radii,
        uv_rect,
        params: [
            filter_mode,
            encode_alpha_mode(desc.alpha_mode)
                + if external_source_is_linear(desc) {
                    4.0
                } else {
                    0.0
                },
            encode_orientation(desc.orientation),
            opacity.clamp(0.0, 1.0),
        ],
        uv_clamp,
        radii_y: clamped_radii,
        shape_clip: [
            0,
            0,
            pack_corner_p_pair(p_arr[0], p_arr[1]),
            pack_corner_p_pair(p_arr[2], p_arr[3]),
        ],
    };
    let mut bytes = Vec::with_capacity(IMAGE_STRIDE as usize);
    pack_image(&mut bytes, inst);

    let inst_buf = device
        .create_buffer(&BufferDescriptor {
            label: Some("zenui external lease instance"),
            size: IMAGE_STRIDE,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        })
        .map_err(|e| RenderError::Render {
            message: e.to_string(),
        })?;
    if let Err(e) = device.write_buffer(inst_buf, 0, &bytes) {
        device.destroy_buffer(inst_buf);
        return Err(RenderError::Render {
            message: e.to_string(),
        });
    }
    let ext_bg = match device.create_bind_group(&BindGroupDescriptor {
        label: Some("zenui external lease bg"),
        layout: image_bgl,
        entries: &[
            BindSlotEntry {
                binding: 0,
                resource: BindSlotResource::TextureView(ext_view),
            },
            BindSlotEntry {
                binding: 1,
                resource: BindSlotResource::Sampler(samplers.nearest),
            },
            BindSlotEntry {
                binding: 2,
                resource: BindSlotResource::Sampler(samplers.linear),
            },
            BindSlotEntry {
                binding: 3,
                resource: BindSlotResource::Sampler(samplers.trilinear),
            },
        ],
    }) {
        Ok(bg) => bg,
        Err(e) => {
            device.destroy_buffer(inst_buf);
            return Err(RenderError::Render {
                message: e.to_string(),
            });
        }
    };

    let att = ColorAttachment {
        view: target_view,
        load_op: match clear_color {
            Some(c) => LoadOp::Clear(c),
            None => LoadOp::Load,
        },
        store_op: StoreOp::Store,
    };
    recorder.begin_render_pass(&RenderPassDescriptor {
        label: Some("zenui external surface lease pass"),
        color_attachments: &[att],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    recorder.set_pipeline(image_pipeline);
    recorder.set_bind_slots(0, vp_bg, &[0]);
    recorder.set_bind_slots(1, ext_bg, &[]);
    recorder.set_vertex_buffer(0, inst_buf, 0, None);
    recorder.draw(0..4, 0..1);
    recorder.end_render_pass();

    Ok((ext_bg, inst_buf))
}

/// 将 2D 图像叶节点（含 `object-fit`、椭圆/凸超椭圆四角解析圆角裁剪、共享 `ClipChain` 与占位框）降级为原生 SDF 实例。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_image_foreground(
    image: &ImageElement,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    target_is_linear_fp16: bool,
    clip_phys: [f32; 4],
    ancestor_clips: &[ClipChainNode],
    clip_dedup_floor: usize,
    clip_arena: &mut ClipChainArena,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
    quads: &mut Vec<QuadInstance>,
    images: &mut Vec<ImageInstance>,
    prims: &mut Vec<ForegroundPrim>,
) -> Option<[f32; 4]> {
    let content = image.content_rect();
    if !(content.x.is_finite()
        && content.y.is_finite()
        && content.width.is_finite()
        && content.height.is_finite())
    {
        return None;
    }
    if content.width <= 0.0 || content.height <= 0.0 {
        return Some([0.0; 4]);
    }
    let clip = KurboRect::new(
        f64::from(content.x),
        f64::from(content.y),
        f64::from(content.right()),
        f64::from(content.bottom()),
    );
    let corners = CornerRadii::resolve(style, visuals, clip);
    let (rx, ry, cp) = tier0_phys_radii_and_p(corners, sx, sy)?;
    let content_phys = [
        (clip.x0 as f32) * sx + tx,
        (clip.y0 as f32) * sy + ty,
        (clip.x1 as f32) * sx + tx,
        (clip.y1 as f32) * sy + ty,
    ];
    let p_lo = pack_corner_p_pair(cp[0], cp[1]);
    let p_hi = pack_corner_p_pair(cp[2], cp[3]);

    if let Some(asset) = image.asset()
        && !image.is_placeholder()
    {
        let handle = asset.handle();
        let dest = image.rect();
        if !(dest.x.is_finite()
            && dest.y.is_finite()
            && dest.width.is_finite()
            && dest.height.is_finite())
        {
            return None;
        }
        if dest.width <= 0.0 || dest.height <= 0.0 || handle.width() == 0 || handle.height() == 0 {
            return Some([0.0; 4]);
        }
        let gx0 = dest.x.max(content.x);
        let gy0 = dest.y.max(content.y);
        let gx1 = dest.right().min(content.right());
        let gy1 = dest.bottom().min(content.bottom());
        if gx1 <= gx0 || gy1 <= gy0 {
            return Some([0.0; 4]);
        }
        let geom_phys = [gx0 * sx + tx, gy0 * sy + ty, gx1 * sx + tx, gy1 * sy + ty];
        let clipped = intersect_rect4(geom_phys, clip_phys);
        if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
            return Some([0.0; 4]);
        }
        let same_box = (geom_phys[0] - content_phys[0]).abs() <= 1e-3
            && (geom_phys[1] - content_phys[1]).abs() <= 1e-3
            && (geom_phys[2] - content_phys[2]).abs() <= 1e-3
            && (geom_phys[3] - content_phys[3]).abs() <= 1e-3;
        let (check_rx, check_ry, check_cp) = if same_box {
            (rx, ry, cp)
        } else {
            ([0.0; 4], [0.0; 4], [0.0; 4])
        };
        let cc_ref = build_pruned_clip_chain(
            ancestor_clips,
            geom_phys,
            check_rx,
            check_ry,
            check_cp,
            clip_dedup_floor,
            clip_arena,
        )?;
        let u0 = (gx0 - dest.x) / dest.width;
        let v0 = (gy0 - dest.y) / dest.height;
        let u1 = (gx1 - dest.x) / dest.width;
        let v1 = (gy1 - dest.y) / dest.height;
        if !(u0.is_finite() && v0.is_finite() && u1.is_finite() && v1.is_finite()) {
            return None;
        }
        let filter_mode = match visuals.map_or(ImageRenderingVal::Auto, |v| v.image_rendering) {
            ImageRenderingVal::Pixelated | ImageRenderingVal::CrispEdges => 0.0_f32,
            ImageRenderingVal::Auto => {
                if handle.mip_eligible() && handle.width().max(handle.height()) > 1 {
                    2.0_f32
                } else {
                    1.0_f32
                }
            }
        };
        let ii = images.len();
        images.push(ImageInstance {
            texture_id: handle.id(),
            bounds: geom_phys,
            clip_rect: clip_phys,
            content_bounds: content_phys,
            radii: rx,
            uv_rect: [u0, v0, u1, v1],
            params: [
                filter_mode,
                encode_alpha_mode(ExternalAlphaMode::Premultiplied),
                encode_orientation(ExternalOrientation::TopLeft),
                1.0,
            ],
            uv_clamp: [0.0, 0.0, 1.0, 1.0],
            radii_y: ry,
            shape_clip: [cc_ref.start, cc_ref.count, p_lo, p_hi],
        });
        prims.push(ForegroundPrim::Image(ii));
        return Some(clipped);
    }

    // 占位图像：与 `paint::paint_image` 一致，绘制 `palette.control` 底色 + 内裁 `0.5px` `palette.border` 边框。
    let clipped = intersect_rect4(content_phys, clip_phys);
    if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
        return Some([0.0; 4]);
    }
    let bw = [0.5 * sy, 0.5 * sx, 0.5 * sy, 0.5 * sx];
    let (_clamped, crosses) = super::sdf_backdrop::check_solid_border_inner_clamp(
        content_phys[2] - content_phys[0],
        content_phys[3] - content_phys[1],
        rx,
        ry,
        corners,
        bw,
    );
    if crosses {
        return None;
    }
    let cc_ref = build_pruned_clip_chain(
        ancestor_clips,
        content_phys,
        rx,
        ry,
        cp,
        clip_dedup_floor,
        clip_arena,
    )?;
    let qi = quads.len();
    quads.push(QuadInstance {
        bounds: content_phys,
        clip_rect: clip_phys,
        radii: rx,
        border_widths: bw,
        bg_color: rgba_to_target_f32(palette.control, target_is_linear_fp16),
        border_or_bg2: rgba_to_target_f32(palette.border, target_is_linear_fp16),
        extra: [0.0; 4],
        radii_y: ry,
        shape_clip: [cc_ref.start, cc_ref.count, p_lo, p_hi],
    });
    prims.push(ForegroundPrim::Quad(qi));
    Some(clipped)
}

use crate::icon::compositor_raster::{IconPaintPlan, resolve_icon_layers_and_ops};
use crate::icon::decode::should_auto_mirror_icon;

/// 动效/缩放图标半倍频程光栅化分桶（物理边长，像素）；与 `E / B` 等比四边缩放解耦，消除 √2× 跳变。
const ICON_HALF_OCTAVE_BUCKETS: [f32; 9] =
    [16.0, 23.0, 32.0, 45.0, 64.0, 91.0, 128.0, 181.0, 256.0];

/// 按静态（1/4 px 量化）或动效（半倍频程分桶）策略计算图标光栅化物理边长 `B`；
/// 超过 256 px 上限（动效分桶含 `1e-3 px` 旋转舍入容差，即 `> 256.001 px`）回退 Lane 3。
///
/// 动效分桶允许 `1e-3 px` 容差，消除纯旋转 `cos²θ + sin²θ` 的 1-ULP 舍入将精确桶边长（如 `16.000002`）
/// 误抬至下一半倍频程档位（如 `23.0`）导致的无谓图集抖动。
#[inline]
fn select_icon_raster_side(exact_phys_side: f32, animated_scale: bool) -> Option<f32> {
    if !(exact_phys_side.is_finite() && exact_phys_side > 0.0) {
        return None;
    }
    if animated_scale {
        ICON_HALF_OCTAVE_BUCKETS
            .into_iter()
            .find(|&bucket| bucket + 1e-3 >= exact_phys_side)
    } else {
        let quantized = (exact_phys_side * 4.0).round().max(1.0) / 4.0;
        (quantized <= 256.0).then_some(quantized)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_icon_sprite(
    icon: &IconElement,
    world_phys: [f32; 6],
    is_axis_aligned_positive: bool,
    target_is_linear_fp16: bool,
    clip_phys: [f32; 4],
    ancestor_clips: &[ClipChainNode],
    clip_dedup_floor: usize,
    clip_arena: &mut ClipChainArena,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
    atlas: &mut SdfMaskAtlas,
    sprites: &mut Vec<SpriteInstance>,
    prims: &mut Vec<ForegroundPrim>,
) -> Option<[f32; 4]> {
    let icon_scale = icon.scale();
    if !(icon_scale.is_finite() && icon_scale > 0.0) {
        return Some([0.0; 4]);
    }
    let [a, b, c, d, tx, ty] = world_phys;
    let scale_x_sq = a * a + b * b;
    let scale_y_sq = c * c + d * d;
    let dot_xy = a * c + b * d;
    if !(scale_x_sq.is_finite()
        && scale_y_sq.is_finite()
        && dot_xy.is_finite()
        && scale_x_sq > 1e-8
        && scale_y_sq > 1e-8)
    {
        return None;
    }
    let phys_s = scale_x_sq.sqrt();
    let phys_sy = scale_y_sq.sqrt();
    if (phys_s - phys_sy).abs() > 1e-3 * phys_s.max(1.0) || dot_xy.abs() > 1e-3 * scale_x_sq {
        return None;
    }

    let (layers, plan) = resolve_icon_layers_and_ops(icon, style, visuals, palette);
    let exact_phys_side = ICON_DESIGN_SIZE * icon_scale * phys_s;
    let bucket_side = select_icon_raster_side(exact_phys_side, icon.is_animated_scale())?;
    let design_to_phys_raster = bucket_side / ICON_DESIGN_SIZE;
    let scale_ratio = exact_phys_side / bucket_side;

    let (slot, mode_flag, sprite_color) = match &plan {
        IconPaintPlan::Empty => return Some([0.0; 4]),
        IconPaintPlan::MaskR8 { rgba, ops } => {
            let slot =
                atlas.get_or_rasterize_icon_mask(icon, &layers, ops, design_to_phys_raster)?;
            (
                slot,
                0.0_f32,
                rgba_to_target_f32(*rgba, target_is_linear_fp16),
            )
        }
        IconPaintPlan::ColorRgba8 { ops } => {
            let slot =
                atlas.get_or_rasterize_icon_color(icon, &layers, ops, design_to_phys_raster)?;
            (slot, 1.0_f32, [1.0, 1.0, 1.0, 1.0])
        }
    };
    let AtlasSlot::Occupied(ar) = slot else {
        return Some([0.0; 4]);
    };

    let world_det = a * d - b * c;
    let auto_mirror = should_auto_mirror_icon(
        icon.flags(),
        style.direction(),
        icon.mirror_opt_out(),
        icon.own_transform_identity(),
        world_det,
        icon.transform_origin_default_center(),
    );

    let orig = icon.origin();
    let (vb_w, _) = icon.viewbox_size();
    let side_w = vb_w * icon_scale;
    let (local_ox, local_oy) = if auto_mirror {
        (orig.x + side_w, orig.y)
    } else {
        (orig.x, orig.y)
    };
    let p_orig_x = a * local_ox + c * local_oy + tx;
    let p_orig_y = b * local_ox + d * local_oy + ty;

    let unit_scale = (scale_ratio - 1.0).abs() < 1e-4;
    let int_aligned = is_axis_aligned_positive
        && unit_scale
        && (p_orig_x - p_orig_x.round()).abs() < 1e-3
        && (p_orig_y - p_orig_y.round()).abs() < 1e-3;

    let (origin, axis_x, axis_y, uv_rect, use_linear) = if int_aligned && !auto_mirror {
        let ox = p_orig_x.round() + f32::from(ar.bearing_x);
        let oy = p_orig_y.round() + f32::from(ar.bearing_y);
        (
            [ox, oy],
            [f32::from(ar.w), 0.0],
            [0.0, f32::from(ar.h)],
            ar.uv_tight(),
            0.0_f32,
        )
    } else if int_aligned && auto_mirror {
        let ox = p_orig_x.round() - f32::from(ar.bearing_x);
        let oy = p_orig_y.round() + f32::from(ar.bearing_y);
        (
            [ox, oy],
            [-f32::from(ar.w), 0.0],
            [0.0, f32::from(ar.h)],
            ar.uv_tight(),
            0.0_f32,
        )
    } else {
        let ux = if auto_mirror {
            [-a / phys_s, -b / phys_s]
        } else {
            [a / phys_s, b / phys_s]
        };
        let uy = [c / phys_s, d / phys_s];
        let lx0 = (f32::from(ar.bearing_x) - 0.5) * scale_ratio;
        let ly0 = (f32::from(ar.bearing_y) - 0.5) * scale_ratio;
        let ew = (f32::from(ar.w) + 1.0) * scale_ratio;
        let eh = (f32::from(ar.h) + 1.0) * scale_ratio;
        let ox = p_orig_x + lx0 * ux[0] + ly0 * uy[0];
        let oy = p_orig_y + lx0 * ux[1] + ly0 * uy[1];
        (
            [ox, oy],
            [ew * ux[0], ew * ux[1]],
            [eh * uy[0], eh * uy[1]],
            ar.uv_padded_center(),
            1.0_f32,
        )
    };

    let c0 = origin;
    let c1 = [origin[0] + axis_x[0], origin[1] + axis_x[1]];
    let c2 = [origin[0] + axis_y[0], origin[1] + axis_y[1]];
    let c3 = [
        origin[0] + axis_x[0] + axis_y[0],
        origin[1] + axis_x[1] + axis_y[1],
    ];
    let sprite_aabb = [
        c0[0].min(c1[0]).min(c2[0]).min(c3[0]),
        c0[1].min(c1[1]).min(c2[1]).min(c3[1]),
        c0[0].max(c1[0]).max(c2[0]).max(c3[0]),
        c0[1].max(c1[1]).max(c2[1]).max(c3[1]),
    ];
    let clipped = intersect_rect4(sprite_aabb, clip_phys);
    if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
        return Some([0.0; 4]);
    }
    let cc_ref = build_pruned_clip_chain(
        ancestor_clips,
        sprite_aabb,
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        clip_dedup_floor,
        clip_arena,
    )?;

    let si = sprites.len();
    sprites.push(SpriteInstance {
        page_kind: ar.kind,
        page: ar.page,
        origin_axis_x: [origin[0], origin[1], axis_x[0], axis_x[1]],
        axis_y_flags: [axis_y[0], axis_y[1], use_linear, mode_flag],
        uv_rect,
        clip_rect: clip_phys,
        color: sprite_color,
        clip_chain: [cc_ref.start, cc_ref.count, 0, 0],
    });
    prims.push(ForegroundPrim::Sprite(si));
    Some(clipped)
}

/// 静态 `SubpixelEligibility` 门禁：仅在不透明主目标、设备具备双源混合且条纹方向已知时返回 `Some(is_bgr)`。
#[inline]
pub(super) const fn subpixel_lcd_is_bgr(
    opacity_class: TargetOpacityClass,
    dual_source_blending: bool,
    layout: SubpixelLayout,
) -> Option<bool> {
    if !dual_source_blending || !matches!(opacity_class, TargetOpacityClass::OpaqueScanout) {
        return None;
    }
    match layout {
        SubpixelLayout::Rgb => Some(false),
        SubpixelLayout::Bgr => Some(true),
        SubpixelLayout::Unknown | SubpixelLayout::VerticalRgb | SubpixelLayout::VerticalBgr => None,
    }
}

/// 一份图像内容上传到当前设备后的纹理（析构时自动经 [`RenderDevice`] 释放句柄）。
struct CachedImageTexture {
    device: PlatformDevice,
    epoch: u64,
    last_used_frame: u64,
    texture: GpuTextureId,
    view_id: TextureViewId,
    ext_handle: ExternalTextureHandle,
    lease: SurfaceLease,
    bind_group: Option<BindGroupId>,
}

impl Drop for CachedImageTexture {
    fn drop(&mut self) {
        if let Some(bg) = self.bind_group.take() {
            self.device.destroy_bind_group(bg);
        }
        self.device.unregister_external_texture(self.ext_handle);
        self.device.destroy_texture_view(self.view_id);
        self.device.destroy_texture(self.texture);
    }
}

/// 挂在 [`super::GpuRenderer`] 内的 2D 图像常驻纹理、GPU Mipmap 降采样器与 [`SurfaceLease`] 绑定缓存。
pub(super) struct ImageTextureCache {
    epoch: u64,
    // 字段顺序有意安排：析构时先释放可能持有瞬态单层视图与绑定组的 `mip_gen`，再释放底层 `images` 纹理。
    mip_gen: Option<MipDownsampleState>,
    images: HashMap<u64, CachedImageTexture>,
    seen_images: HashSet<u64>,
    /// 本帧已插入缓存但对应命令录制器尚未提交至 GPU 队列的新上传图像 ID（供失败路径原子回滚）。
    frame_uploaded_ids: Vec<u64>,
    frame_seq: u64,
    uploads: u64,
}

impl ImageTextureCache {
    pub(super) fn new(epoch: u64) -> Self {
        Self {
            epoch,
            mip_gen: None,
            images: HashMap::new(),
            seen_images: HashSet::new(),
            frame_uploaded_ids: Vec::new(),
            frame_seq: 0,
            uploads: 0,
        }
    }

    /// 帧提交完成后确认本帧新上传图像已落地 GPU，并释放 Mipmap 生成过程中暂挂的瞬态视图与绑定组。
    pub(super) fn commit_submitted_uploads(&mut self) {
        self.frame_uploaded_ids.clear();
        self.clear_ephemeral_mip_resources();
    }

    /// 帧编码或提交失败时原子回滚尚未提交的新上传图像，避免未执行 `mip_downsample` 的纹理滞留缓存污染后续帧。
    pub(super) fn rollback_unsubmitted_uploads(&mut self) {
        // 先释放可能引用待删除纹理子层视图的瞬态绑定组与单层视图，再销毁父纹理。
        self.clear_ephemeral_mip_resources();
        for id in self.frame_uploaded_ids.drain(..) {
            self.images.remove(&id);
        }
    }

    /// 释放本帧 GPU Mipmap 生成过程中暂挂的临时绑定组、单层视图与旧暂存目标。
    pub(super) fn clear_ephemeral_mip_resources(&mut self) {
        if let Some(mip) = self.mip_gen.as_mut() {
            mip.clear_ephemeral();
        }
    }

    pub(super) fn stats(&self) -> ImageTextureStats {
        ImageTextureStats {
            epoch: self.epoch,
            uploads: self.uploads,
            resident: self.images.len(),
        }
    }

    /// 释放全部缓存图像的 `BindGroupId`（格式重建 `image_bgl` 前调用，保留已上传纹理与外部租约避免重传）。
    pub(super) fn clear_bind_groups(&mut self, backend: &PlatformDevice) {
        for entry in self.images.values_mut() {
            if let Some(bg) = entry.bind_group.take() {
                backend.destroy_bind_group(bg);
            }
        }
    }

    /// 按需为本帧活跃且通过 [`SurfaceLease::validate_for_consume`] 校验的图像建立 `@group(1)` 绑定组。
    pub(super) fn prepare_bind_groups(
        &mut self,
        backend: &PlatformDevice,
        image_bgl: BindSlotLayoutId,
        samplers: &SharedAtlasSamplers,
    ) -> HashMap<u64, BindGroupId> {
        let dev_epoch = backend.epoch();
        let mut out = HashMap::with_capacity(self.seen_images.len());
        for &id in &self.seen_images {
            let Some(entry) = self.images.get_mut(&id) else {
                continue;
            };
            if entry.epoch != self.epoch
                || entry
                    .lease
                    .validate_for_consume(dev_epoch, backend.adapter_luid())
                    .is_err()
            {
                continue;
            }
            let bg = *entry.bind_group.get_or_insert_with(|| {
                backend
                    .create_bind_group(&BindGroupDescriptor {
                        label: Some("zenui sdf image bg"),
                        layout: image_bgl,
                        entries: &[
                            BindSlotEntry {
                                binding: 0,
                                resource: BindSlotResource::TextureView(entry.view_id),
                            },
                            BindSlotEntry {
                                binding: 1,
                                resource: BindSlotResource::Sampler(samplers.nearest),
                            },
                            BindSlotEntry {
                                binding: 2,
                                resource: BindSlotResource::Sampler(samplers.linear),
                            },
                            BindSlotEntry {
                                binding: 3,
                                resource: BindSlotResource::Sampler(samplers.trilinear),
                            },
                        ],
                    })
                    .expect("sdf image bind group")
            });
            out.insert(id, bg);
        }
        out
    }

    /// 查询指定已上传图像纹理的物理尺寸（供 `SparseStrips` 图像画刷构造仿射 UV）。
    pub(super) fn image_dimensions(&self, texture_id: u64) -> Option<(u32, u32)> {
        let entry = self.images.get(&texture_id)?;
        Some((entry.lease.desc().width, entry.lease.desc().height))
    }

    /// 按需为单个指定图像准备或复用 `@group(1)`/`@group(2)` 绑定组（同步校验设备纪元与租约有效性）。
    pub(super) fn prepare_single_bind_group(
        &mut self,
        backend: &PlatformDevice,
        image_bgl: BindSlotLayoutId,
        samplers: &SharedAtlasSamplers,
        texture_id: u64,
    ) -> Option<BindGroupId> {
        let dev_epoch = backend.epoch();
        let entry = self.images.get_mut(&texture_id)?;
        if entry.epoch != self.epoch
            || entry
                .lease
                .validate_for_consume(dev_epoch, backend.adapter_luid())
                .is_err()
        {
            return None;
        }
        let bg = *entry.bind_group.get_or_insert_with(|| {
            backend
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui sdf image bg"),
                    layout: image_bgl,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::TextureView(entry.view_id),
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::Sampler(samplers.nearest),
                        },
                        BindSlotEntry {
                            binding: 2,
                            resource: BindSlotResource::Sampler(samplers.linear),
                        },
                        BindSlotEntry {
                            binding: 3,
                            resource: BindSlotResource::Sampler(samplers.trilinear),
                        },
                    ],
                })
                .expect("sdf image bind group")
        });
        Some(bg)
    }

    /// 为本帧实际绘制到的图像准备 GPU 纹理（含全链 GPU Mipmap 生成）并登记 [`ExternalTextureHandle`] / [`SurfaceLease`]。
    pub(super) fn sync_frame<R: CommandRecorder>(
        &mut self,
        backend: &PlatformDevice,
        linear_sampler: SamplerId,
        frame: &PaintFrame,
        recorder: &mut R,
    ) -> Result<(), RenderError> {
        self.seen_images.clear();
        if frame.display_list.image_item_indices.is_empty() {
            if self.images.len() > MAX_RESIDENT_IMAGE_TEXTURES {
                self.frame_seq = self.frame_seq.saturating_add(1);
                let cur_seq = self.frame_seq;
                self.evict_stale(cur_seq);
            }
            return Ok(());
        }
        self.frame_seq = self.frame_seq.saturating_add(1);
        let cur_seq = self.frame_seq;
        let rollback_floor = self.frame_uploaded_ids.len();
        for &item_idx in frame.display_list.image_item_indices.iter() {
            let item = &frame.display_list.items[item_idx as usize];
            let crate::scene::DisplayPayload::Element { element, .. } = &item.payload else {
                continue;
            };
            let Some(image) = &element.image else {
                continue;
            };
            if image.is_placeholder() {
                continue;
            }
            let Some(asset) = image.asset() else {
                continue;
            };
            let handle = asset.handle();
            if !self.seen_images.insert(handle.id()) {
                continue;
            }
            if let Err(err) = self.ensure_image_uploaded(
                backend,
                linear_sampler,
                handle,
                asset,
                cur_seq,
                recorder,
            ) {
                // 同帧后续图像失败时立即撤销本帧已写入缓存但未提交 GPU 的新上传纹理，防止未生成 mip 的纹理污染后续帧。
                self.clear_ephemeral_mip_resources();
                for id in self.frame_uploaded_ids.drain(rollback_floor..) {
                    self.images.remove(&id);
                }
                return Err(err);
            }
        }
        self.evict_stale(cur_seq);
        Ok(())
    }

    fn evict_stale(&mut self, cur_seq: u64) {
        if self.images.len() <= MAX_RESIDENT_IMAGE_TEXTURES {
            return;
        }
        let excess = self.images.len() - MAX_RESIDENT_IMAGE_TEXTURES;
        let mut candidates: Vec<(u64, u64)> = self
            .images
            .iter()
            .filter(|(_, entry)| entry.last_used_frame < cur_seq)
            .map(|(&id, entry)| (entry.last_used_frame, id))
            .collect();
        if candidates.is_empty() {
            return;
        }
        candidates.sort_unstable();
        for &(_, id) in candidates.iter().take(excess) {
            self.images.remove(&id);
        }
    }

    fn ensure_image_uploaded<R: CommandRecorder>(
        &mut self,
        backend: &PlatformDevice,
        linear_sampler: SamplerId,
        handle: ImageHandle,
        asset: &ImageAsset,
        cur_seq: u64,
        recorder: &mut R,
    ) -> Result<(), RenderError> {
        if let Some(cached) = self.images.get_mut(&handle.id())
            && cached.epoch == self.epoch
        {
            cached.last_used_frame = cur_seq;
            return Ok(());
        }
        self.images.remove(&handle.id());
        self.upload_image(backend, linear_sampler, handle, asset, cur_seq, recorder)
    }

    fn upload_image<R: CommandRecorder>(
        &mut self,
        backend: &PlatformDevice,
        linear_sampler: SamplerId,
        handle: ImageHandle,
        asset: &ImageAsset,
        cur_seq: u64,
        recorder: &mut R,
    ) -> Result<(), RenderError> {
        let limit = backend.capabilities().max_texture_dimension_2d;
        if handle.width() > limit || handle.height() > limit {
            return Err(RenderError::ImageTooLarge {
                width: handle.width(),
                height: handle.height(),
                limit,
            });
        }
        let max_dim = handle.width().max(handle.height());
        let mip_levels = if handle.mip_eligible() && max_dim > 1 {
            32 - max_dim.leading_zeros()
        } else {
            1
        };
        let texture = backend
            .create_texture(&TextureDescriptor {
                label: Some("zenui image texture"),
                size: Extent3d::d2(handle.width(), handle.height()),
                mip_level_count: mip_levels,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            })
            .map_err(|error| RenderError::Render {
                message: error.to_string(),
            })?;
        if let Err(error) = backend.write_texture_region(
            TextureCopyOrigin {
                texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            asset.pixels(),
            TextureDataLayout {
                offset: 0,
                bytes_per_row: handle.width() * 4,
                rows_per_image: Some(handle.height()),
            },
            Extent3d::d2(handle.width(), handle.height()),
        ) {
            backend.destroy_texture(texture);
            return Err(RenderError::Render {
                message: error.to_string(),
            });
        }
        if mip_levels > 1 {
            let mip_gen = self
                .mip_gen
                .get_or_insert_with(|| MipDownsampleState::new(backend));
            if let Err(error) = mip_gen.record_mip_chain(
                texture,
                handle.width(),
                handle.height(),
                mip_levels,
                linear_sampler,
                recorder,
            ) {
                mip_gen.clear_ephemeral();
                backend.destroy_texture(texture);
                return Err(error);
            }
        }
        let view_id = match backend.create_texture_view(texture, &TextureViewDescriptor::default())
        {
            Ok(v) => v,
            Err(error) => {
                self.clear_ephemeral_mip_resources();
                backend.destroy_texture(texture);
                return Err(RenderError::Render {
                    message: error.to_string(),
                });
            }
        };
        let ext_desc = ExternalTextureDesc {
            width: handle.width(),
            height: handle.height(),
            format: TextureFormat::Rgba8Unorm,
            color_space: ColorSpace::LegacySrgb8,
            alpha_mode: ExternalAlphaMode::Premultiplied,
            source_crop: None,
            orientation: ExternalOrientation::TopLeft,
            sync: ExternalSyncKind::SameQueue,
        };
        let ext_handle = match backend.register_external_texture_view(ext_desc, view_id) {
            Ok(h) => h,
            Err(error) => {
                self.clear_ephemeral_mip_resources();
                backend.destroy_texture_view(view_id);
                backend.destroy_texture(texture);
                return Err(RenderError::Render {
                    message: error.to_string(),
                });
            }
        };
        let lease = SurfaceLease::new(
            ext_handle,
            backend.epoch().get(),
            cur_seq,
            backend.adapter_luid(),
            ext_desc,
        );
        self.images.insert(
            handle.id(),
            CachedImageTexture {
                device: backend.clone(),
                epoch: self.epoch,
                last_used_frame: cur_seq,
                texture,
                view_id,
                ext_handle,
                lease,
                bind_group: None,
            },
        );
        self.frame_uploaded_ids.push(handle.id());
        self.uploads += 1;
        Ok(())
    }
}

#[cfg(test)]
#[path = "sdf_image_tests.rs"]
mod tests;

//! 原生 `sdf_image` 2D 图像/外部纹理管线与双源混合 `sdf_lcd_text` 管线构建器（`#![forbid(unsafe_code)]`）。
//!
//! - [`ImageInstance`]：112 B 顶点实例数据 + `texture_id` 句柄，支持 `object-fit`、四角精确解析圆角裁剪、
//!   `source_crop` 半纹素夹紧、全部 [`ExternalAlphaMode`] 与 [`ExternalOrientation`]；
//! - [`create_image_pipeline`] 与 [`create_lcd_text_pipeline`] 均复用 `SdfMaskAtlas` 的 `@group(1)` 静态槽位布局
//!   与共享 `(nearest, linear)` 采样器，零额外布局与采样器开销。

use std::collections::{HashMap, HashSet};

use vello_common::kurbo::Rect as KurboRect;
use vello_gpu::{TextureBindings, TextureId};
use wgpu::TextureView;
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource, BlendMode,
    BufferDescriptor, BufferUsages, ClearColor, ColorAttachment, ColorSpace, ColorTargetState,
    ColorWrites, CommandRecorder, Extent3d, ExternalAlphaMode, ExternalOrientation,
    ExternalSyncKind, ExternalTextureDesc, ExternalTextureHandle, LoadOp, Origin3d,
    PrimitiveTopology, RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor,
    RenderPipelineId, ShaderModuleDescriptor, ShaderSourcePayload, StoreOp, SubpixelLayout,
    SurfaceLease, TargetOpacityClass, TextureCopyOrigin, TextureDataLayout, TextureDescriptor,
    TextureFormat, TextureId as GpuTextureId, TextureUsages, TextureViewDescriptor, TextureViewId,
    VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};
use zenui_style::cascade::ImageRenderingVal;

use super::atlas_pool::SharedAtlasSamplers;
use super::sdf_backdrop::all_rounded_clips_contain;
use super::sdf_foreground::ForegroundPrim;
use super::sdf_pipeline::QuadInstance;
use super::sdf_planner::{circular_phys_radii, intersect_rect4, rgba_to_f32};
use super::wgpu_backend::WgpuDevice;
use super::{ImageTextureStats, RenderError, RenderPalette};
use crate::image::{ImageAsset, ImageElement, ImageHandle};
use crate::paint::{CornerRadii, PaintFrame};
use crate::scene::{PaintVisuals, ResolvedStyle};

/// 图像纹理常驻缓存上限；超出时按最近最少使用驱逐非本帧纹理，避免长生命周期图片流泄漏显存。
const MAX_RESIDENT_IMAGE_TEXTURES: usize = 512;

const WGSL_SDF_SPRITE: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_sprite.wgsl")
);

const WGSL_SDF_IMAGE: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_image.wgsl")
);

const WGSL_SDF_LCD_TEXT: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_lcd_text.wgsl")
);

pub(super) const IMAGE_STRIDE: u64 = 112;

const IMAGE_ATTRS: [VertexAttribute; 7] = [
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

/// 单个原生 2D 图像 / 外部纹理实例（112 B 顶点数据 + 图像资源键）。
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
    /// 四角圆形物理圆角半径 `[tl, tr, br, bl]`。
    pub(super) radii: [f32; 4],
    /// 映射至 `bounds` 的归一化源 UV `[u0, v0, u1, v1]`。
    pub(super) uv_rect: [f32; 4],
    /// `[use_linear, alpha_mode, orientation, opacity]`。
    pub(super) params: [f32; 4],
    /// 半纹素 UV 夹紧边界 `[min_u, min_v, max_u, max_v]`。
    pub(super) uv_clamp: [f32; 4],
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
    ] {
        for f in v {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
}

pub(super) fn create_image_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    atlas_bgl: BindSlotLayoutId,
    format: TextureFormat,
) -> RenderPipelineId {
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf image pipeline"),
            bind_slot_layouts: &[vp_bgl, atlas_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf image shader"),
                source: ShaderSourcePayload::Wgsl(WGSL_SDF_IMAGE),
                vertex_entry: Some("vs_image"),
                fragment_entry: Some("fs_image"),
                compute_entry: None,
                sha256: None,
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
            depth_stencil: None,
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
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf sprite pipeline"),
            bind_slot_layouts: &[vp_bgl, atlas_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf sprite shader"),
                source: ShaderSourcePayload::Wgsl(WGSL_SDF_SPRITE),
                vertex_entry: Some("vs_sprite"),
                fragment_entry: Some("fs_sprite"),
                compute_entry: None,
                sha256: None,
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
            depth_stencil: None,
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
                source: ShaderSourcePayload::Wgsl(WGSL_SDF_LCD_TEXT),
                vertex_entry: Some("vs_lcd_text"),
                fragment_entry: Some("fs_lcd_text"),
                compute_entry: None,
                sha256: None,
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
            depth_stencil: None,
        })
        .ok()
}

/// 校验外部 [`SurfaceLease`]（设备纪元、适配器 LUID、尺寸与 `source_crop`）并经原生 `sdf_image` 管线合成至目标。
///
/// 外部租约绝不进入瞬态别名堆；本函数在完成录制后自动销毁临时单次绑定组与实例缓冲，
/// 并在 `CommandBuffer` 消费完之后保证 `LiveResourceCounts` 零泄漏。
#[allow(clippy::too_many_arguments)]
pub(super) fn encode_external_surface_lease_draw(
    device: &WgpuDevice,
    vp_bg: BindGroupId,
    atlas_bgl: BindSlotLayoutId,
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
    lease
        .validate_for_consume(device.epoch(), None)
        .map_err(|e| RenderError::Render {
            message: e.to_string(),
        })?;
    let (ext_view, reg_desc) =
        device
            .external_texture_view(lease.handle())
            .map_err(|e| RenderError::Render {
                message: e.to_string(),
            })?;
    let desc = lease.desc();
    if desc.width != reg_desc.width
        || desc.height != reg_desc.height
        || desc.format != reg_desc.format
    {
        return Err(RenderError::Render {
            message: String::from(
                "external surface lease dimensions or format do not match registered texture",
            ),
        });
    }
    let w = (dst_rect[2] - dst_rect[0]).max(0.0);
    let h = (dst_rect[3] - dst_rect[1]).max(0.0);
    let clamped_radii = clamp_box_radii(w, h, radii);
    let (uv_rect, uv_clamp) = external_uv_and_clamp(desc.width, desc.height, desc.source_crop);
    let inst = ImageInstance {
        texture_id: lease.handle().id(),
        bounds: dst_rect,
        clip_rect: [0.0, 0.0, target_size.0 as f32, target_size.1 as f32],
        content_bounds: dst_rect,
        radii: clamped_radii,
        uv_rect,
        params: [
            if use_linear { 1.0 } else { 0.0 },
            encode_alpha_mode(desc.alpha_mode),
            encode_orientation(desc.orientation),
            opacity.clamp(0.0, 1.0),
        ],
        uv_clamp,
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
        layout: atlas_bgl,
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

/// 将 2D 图像叶节点（含 `object-fit`、圆形四角解析圆角裁剪与占位框）降级为原生 SDF 实例。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_image_foreground(
    image: &ImageElement,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
    rounded_clips: &[([f32; 4], [f32; 4])],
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
    let phys_radii = circular_phys_radii(corners, sx, sy)?;
    let content_phys = [
        (clip.x0 as f32) * sx + tx,
        (clip.y0 as f32) * sy + ty,
        (clip.x1 as f32) * sx + tx,
        (clip.y1 as f32) * sy + ty,
    ];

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
        if !rounded_clips.is_empty() {
            let check_radii = if (geom_phys[0] - content_phys[0]).abs() <= 1e-3
                && (geom_phys[1] - content_phys[1]).abs() <= 1e-3
                && (geom_phys[2] - content_phys[2]).abs() <= 1e-3
                && (geom_phys[3] - content_phys[3]).abs() <= 1e-3
            {
                phys_radii
            } else {
                [0.0; 4]
            };
            if !all_rounded_clips_contain(rounded_clips, geom_phys, check_radii) {
                return None;
            }
        }
        let u0 = (gx0 - dest.x) / dest.width;
        let v0 = (gy0 - dest.y) / dest.height;
        let u1 = (gx1 - dest.x) / dest.width;
        let v1 = (gy1 - dest.y) / dest.height;
        if !(u0.is_finite() && v0.is_finite() && u1.is_finite() && v1.is_finite()) {
            return None;
        }
        let use_linear = match visuals.map_or(ImageRenderingVal::Auto, |v| v.image_rendering) {
            ImageRenderingVal::Pixelated | ImageRenderingVal::CrispEdges => 0.0_f32,
            ImageRenderingVal::Auto => 1.0_f32,
        };
        let ii = images.len();
        images.push(ImageInstance {
            texture_id: handle.id(),
            bounds: geom_phys,
            clip_rect: clip_phys,
            content_bounds: content_phys,
            radii: phys_radii,
            uv_rect: [u0, v0, u1, v1],
            params: [
                use_linear,
                encode_alpha_mode(ExternalAlphaMode::Premultiplied),
                encode_orientation(ExternalOrientation::TopLeft),
                1.0,
            ],
            uv_clamp: [0.0, 0.0, 1.0, 1.0],
        });
        prims.push(ForegroundPrim::Image(ii));
        return Some(clipped);
    }

    // 占位图像：与 `paint::paint_image` 一致，绘制 `palette.control` 底色 + 内裁 `0.5px` `palette.border` 边框。
    let has_radius = phys_radii.iter().any(|&r| r > 0.0);
    if has_radius && (sx - sy).abs() > 1e-4 {
        return None;
    }
    if !rounded_clips.is_empty()
        && !all_rounded_clips_contain(rounded_clips, content_phys, phys_radii)
    {
        return None;
    }
    let clipped = intersect_rect4(content_phys, clip_phys);
    if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
        return Some([0.0; 4]);
    }
    let qi = quads.len();
    quads.push(QuadInstance {
        bounds: content_phys,
        clip_rect: clip_phys,
        radii: phys_radii,
        border_widths: [0.5 * sy, 0.5 * sx, 0.5 * sy, 0.5 * sx],
        bg_color: rgba_to_f32(palette.control),
        border_or_bg2: rgba_to_f32(palette.border),
        extra: [0.0; 4],
    });
    prims.push(ForegroundPrim::Quad(qi));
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
    device: WgpuDevice,
    epoch: u64,
    last_used_frame: u64,
    texture: GpuTextureId,
    view_id: TextureViewId,
    ext_handle: ExternalTextureHandle,
    lease: SurfaceLease,
    bind_group: Option<BindGroupId>,
    raw_view: TextureView,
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

/// 挂在 [`super::GpuRenderer`] 内的 2D 图像常驻纹理与 [`SurfaceLease`] 绑定缓存。
pub(super) struct ImageTextureCache {
    epoch: u64,
    images: HashMap<u64, CachedImageTexture>,
    seen_images: HashSet<u64>,
    frame_seq: u64,
    uploads: u64,
}

impl ImageTextureCache {
    pub(super) fn new(epoch: u64) -> Self {
        Self {
            epoch,
            images: HashMap::new(),
            seen_images: HashSet::new(),
            frame_seq: 0,
            uploads: 0,
        }
    }

    pub(super) fn stats(&self) -> ImageTextureStats {
        ImageTextureStats {
            epoch: self.epoch,
            uploads: self.uploads,
            resident: self.images.len(),
        }
    }

    /// 释放全部缓存图像的 `BindGroupId`（格式重建 `atlas_bgl` 前调用，保留已上传纹理与外部租约避免重传）。
    pub(super) fn clear_bind_groups(&mut self, backend: &WgpuDevice) {
        for entry in self.images.values_mut() {
            if let Some(bg) = entry.bind_group.take() {
                backend.destroy_bind_group(bg);
            }
        }
    }

    /// 按需为本帧活跃且通过 [`SurfaceLease::validate_for_consume`] 校验的图像建立 `@group(1)` 绑定组。
    pub(super) fn prepare_bind_groups(
        &mut self,
        backend: &WgpuDevice,
        atlas_bgl: BindSlotLayoutId,
        samplers: &SharedAtlasSamplers,
    ) -> HashMap<u64, BindGroupId> {
        let dev_epoch = backend.epoch();
        let mut out = HashMap::with_capacity(self.seen_images.len());
        for &id in &self.seen_images {
            let Some(entry) = self.images.get_mut(&id) else {
                continue;
            };
            if entry.epoch != self.epoch
                || entry.lease.validate_for_consume(dev_epoch, None).is_err()
            {
                continue;
            }
            let bg = *entry.bind_group.get_or_insert_with(|| {
                backend
                    .create_bind_group(&BindGroupDescriptor {
                        label: Some("zenui sdf image bg"),
                        layout: atlas_bgl,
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
        backend: &WgpuDevice,
        atlas_bgl: BindSlotLayoutId,
        samplers: &SharedAtlasSamplers,
        texture_id: u64,
    ) -> Option<BindGroupId> {
        let dev_epoch = backend.epoch();
        let entry = self.images.get_mut(&texture_id)?;
        if entry.epoch != self.epoch || entry.lease.validate_for_consume(dev_epoch, None).is_err() {
            return None;
        }
        let bg = *entry.bind_group.get_or_insert_with(|| {
            backend
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui sdf image bg"),
                    layout: atlas_bgl,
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
                    ],
                })
                .expect("sdf image bind group")
        });
        Some(bg)
    }

    /// 为本帧实际绘制到的图像准备 GPU 纹理并登记 [`ExternalTextureHandle`] / [`SurfaceLease`]。
    pub(super) fn sync_frame(
        &mut self,
        backend: &WgpuDevice,
        frame: &PaintFrame,
    ) -> Result<TextureBindings, RenderError> {
        let mut bindings = TextureBindings::new();
        self.seen_images.clear();
        if frame.display_list.image_item_indices.is_empty() {
            if self.images.len() > MAX_RESIDENT_IMAGE_TEXTURES {
                self.frame_seq = self.frame_seq.saturating_add(1);
                let cur_seq = self.frame_seq;
                self.evict_stale(cur_seq);
            }
            return Ok(bindings);
        }
        self.frame_seq = self.frame_seq.saturating_add(1);
        let cur_seq = self.frame_seq;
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
            let view = self.image_view(backend, handle, asset, cur_seq)?;
            bindings.insert(TextureId(handle.id()), view);
        }
        self.evict_stale(cur_seq);
        Ok(bindings)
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

    fn image_view(
        &mut self,
        backend: &WgpuDevice,
        handle: ImageHandle,
        asset: &ImageAsset,
        cur_seq: u64,
    ) -> Result<TextureView, RenderError> {
        if let Some(cached) = self.images.get_mut(&handle.id())
            && cached.epoch == self.epoch
        {
            cached.last_used_frame = cur_seq;
            return Ok(cached.raw_view.clone());
        }
        self.images.remove(&handle.id());
        self.upload_image(backend, handle, asset, cur_seq)
    }

    fn upload_image(
        &mut self,
        backend: &WgpuDevice,
        handle: ImageHandle,
        asset: &ImageAsset,
        cur_seq: u64,
    ) -> Result<TextureView, RenderError> {
        let limit = backend.capabilities().max_texture_dimension_2d;
        if handle.width() > limit || handle.height() > limit {
            return Err(RenderError::ImageTooLarge {
                width: handle.width(),
                height: handle.height(),
                limit,
            });
        }
        let texture = backend
            .create_texture(&TextureDescriptor::d2(
                Some("zenui image texture"),
                handle.width(),
                handle.height(),
                TextureFormat::Rgba8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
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
        let view_id = match backend.create_texture_view(texture, &TextureViewDescriptor::default())
        {
            Ok(v) => v,
            Err(error) => {
                backend.destroy_texture(texture);
                return Err(RenderError::Render {
                    message: error.to_string(),
                });
            }
        };
        let Some(raw_view) = backend.raw_texture_view(view_id) else {
            backend.destroy_texture_view(view_id);
            backend.destroy_texture(texture);
            return Err(RenderError::Render {
                message: String::from("failed to look up uploaded image texture view"),
            });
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
                backend.destroy_texture_view(view_id);
                backend.destroy_texture(texture);
                return Err(RenderError::Render {
                    message: error.to_string(),
                });
            }
        };
        let lease = SurfaceLease::new(ext_handle, backend.epoch().get(), cur_seq, None, ext_desc);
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
                raw_view: raw_view.clone(),
            },
        );
        self.uploads += 1;
        Ok(raw_view)
    }
}

#[cfg(test)]
#[path = "sdf_image_tests.rs"]
mod tests;

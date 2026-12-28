//! 原生 `sdf_image` 2D 图像/外部纹理管线与双源混合 `sdf_lcd_text` 管线构建器（`#![forbid(unsafe_code)]`）。
//!
//! - [`ImageInstance`]：112 B 顶点实例数据 + `texture_key` 句柄，支持 `object-fit`、四角精确解析圆角裁剪、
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
    let (uv_rect, uv_clamp) = external_uv_and_clamp(desc.width, desc.height, desc.source_crop);
    let inst = ImageInstance {
        texture_id: lease.handle().id(),
        bounds: dst_rect,
        clip_rect: [0.0, 0.0, target_size.0 as f32, target_size.1 as f32],
        content_bounds: dst_rect,
        radii,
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
    recorder.set_bind_slots(0, vp_bg, &[]);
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
mod tests {
    use super::*;
    use crate::gpu::atlas_pool::AtlasPageKind;
    use crate::gpu::sdf_atlas::{AtlasSlot, GlyphSmoothingMode, SdfMaskAtlas};
    use crate::gpu::sdf_pipeline::{SPRITE_ATTRS, SPRITE_STRIDE, SdfPipelines};
    use crate::gpu::wgpu_backend::WgpuBackend;
    use skrifa::FontRef;
    use skrifa::charmap::Charmap;
    use zenui_gpu::{
        ColorSpace, DeviceRequest, Extent3d, ExternalSyncKind, ExternalTextureDesc,
        LiveResourceCounts, Origin3d, RectU32, RenderBackend, TextureCopyOrigin, TextureDataLayout,
        TextureDescriptor, TextureUsages, TextureViewDescriptor,
    };

    #[test]
    fn gpu_external_surface_lease_crop_orientation_alpha_and_rounded_clip_zero_leaks() {
        let Ok(device) = WgpuBackend.create_headless_device(&DeviceRequest::default()) else {
            return;
        };
        // 创建 4×2 源纹理：左半 `[255, 0, 0, 128]`（直通半透红），右半 `[0, 255, 0, 255]`（绿）；
        // 测试 `source_crop = (2, 0, 2, 2)` 仅裁剪右半绿色且在 `Linear` 采样下零红色渗入！
        let src_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("ext src"),
                4,
                2,
                TextureFormat::Rgba8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("src tex");
        let mut src_bytes = vec![0_u8; 4 * 2 * 4];
        for y in 0..2 {
            for x in 0..4 {
                let off = (y * 4 + x) * 4;
                if x < 2 {
                    src_bytes[off..off + 4].copy_from_slice(&[255, 0, 0, 128]);
                } else {
                    src_bytes[off..off + 4].copy_from_slice(&[0, 255, 0, 255]);
                }
            }
        }
        device
            .write_texture_region(
                TextureCopyOrigin {
                    texture: src_tex,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                &src_bytes,
                TextureDataLayout {
                    offset: 0,
                    bytes_per_row: 16,
                    rows_per_image: Some(2),
                },
                Extent3d::d2(4, 2),
            )
            .expect("upload src");
        let src_view = device
            .create_texture_view(src_tex, &TextureViewDescriptor::default())
            .expect("src view");

        let desc = ExternalTextureDesc {
            width: 4,
            height: 2,
            format: TextureFormat::Rgba8Unorm,
            color_space: ColorSpace::LegacySrgb8,
            alpha_mode: ExternalAlphaMode::Straight,
            source_crop: Some(RectU32::new(2, 0, 2, 2)),
            orientation: ExternalOrientation::Rotate90,
            sync: ExternalSyncKind::SameQueue,
        };
        let ext_handle = device
            .register_external_texture_view(desc, src_view)
            .expect("register ext");
        let mut lease = SurfaceLease::new(ext_handle, 1, 1, None, desc);
        assert!(!lease.is_transient_aliasable());

        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("ext dst"),
                64,
                64,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst tex");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        {
            let mut pipes = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
            let samplers = SharedAtlasSamplers::new(&device);
            pipes.upload_viewport_for_size((64, 64), [0, 0, 255, 255]);
            let img_pipe = pipes.ensure_image_pipeline();
            let mut rec = device.create_command_recorder(Some("ext lease draw"));
            let (ext_bg, inst_buf) = encode_external_surface_lease_draw(
                &device,
                pipes.viewport_bg(),
                pipes.atlas_bgl(),
                &samplers,
                img_pipe,
                &lease,
                [8.0, 8.0, 56.0, 56.0],
                [24.0; 4],
                1.0,
                true,
                dst_view,
                (64, 64),
                Some(ClearColor::from_straight_rgba8([0, 0, 255, 255])),
                &mut rec,
            )
            .expect("encode lease");
            let cmd = device.finish_recorder(rec);
            device.submit(cmd).expect("submit lease");
            device.destroy_bind_group(ext_bg);
            device.destroy_buffer(inst_buf);

            // 失效后的租约必须被消费前校验拒绝。
            lease.invalidate();
            let mut rec2 = device.create_command_recorder(Some("invalid lease"));
            assert!(
                encode_external_surface_lease_draw(
                    &device,
                    pipes.viewport_bg(),
                    pipes.atlas_bgl(),
                    &samplers,
                    img_pipe,
                    &lease,
                    [8.0, 8.0, 56.0, 56.0],
                    [0.0; 4],
                    1.0,
                    true,
                    dst_view,
                    (64, 64),
                    None,
                    &mut rec2,
                )
                .is_err()
            );
            let _ = device.finish_recorder(rec2);
        }

        let rb = device
            .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
            .expect("readback");
        // 圆角外侧角点 `(9, 9)` 保持蓝色背景；中心 `(32, 32)` 为裁剪后的纯绿且零红渗入。
        assert_eq!(rb.pixel_4(9, 9), Some([0, 0, 255, 255]));
        assert_eq!(rb.pixel_4(32, 32), Some([0, 255, 0, 255]));
        // 左缘 `(12, 32)` 也严格无红渗色（验证半纹素 `uv_clamp` 阻断 `Linear` 跨裁剪边界）。
        let left_edge = rb.pixel_4(12, 32).expect("left");
        assert_eq!(
            left_edge[0], 0,
            "linear clamp must block red bleed across source_crop"
        );

        device.unregister_external_texture(ext_handle);
        device.destroy_texture_view(src_view);
        device.destroy_texture(src_tex);
        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
    }

    #[test]
    fn gpu_dual_source_lcd_rgb_vs_bgr_swizzles_only_spatial_coverage_not_foreground_color() {
        let Ok(device) = WgpuBackend.create_headless_device(&DeviceRequest::default()) else {
            return;
        };
        if !device.capabilities().dual_source_blending {
            eprintln!("skipping dual-source LCD test: adapter lacks DUAL_SOURCE_BLENDING");
            return;
        }
        let blob = parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY));
        let font = parley::FontData::new(blob, 0);
        let font_ref = FontRef::from_index(font.data.data(), 0).expect("tuffy");
        let gid = Charmap::new(&font_ref).map('H').expect("gid").to_u32();

        let render_with_layout = |layout: SubpixelLayout, fg: [f32; 4]| -> Vec<[u8; 4]> {
            let mut atlas = SdfMaskAtlas::new();
            atlas.begin_frame();
            let AtlasSlot::Occupied(ar) = atlas
                .get_or_rasterize_lcd_glyph(
                    &font,
                    gid,
                    36.0,
                    GlyphSmoothingMode::HintedSmooth,
                    0,
                    0.0,
                    false,
                    &[],
                )
                .expect("lcd glyph")
            else {
                panic!("expected occupied LCD glyph");
            };
            assert_eq!(ar.kind, AtlasPageKind::LcdRgba8);

            let dst_tex = device
                .create_texture(&TextureDescriptor::d2(
                    Some("lcd dst"),
                    64,
                    64,
                    TextureFormat::Rgba8Unorm,
                    TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
                ))
                .expect("lcd dst");
            let dst_view = device
                .create_texture_view(dst_tex, &TextureViewDescriptor::default())
                .expect("lcd view");
            let mut pipes = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
            pipes.upload_viewport_for_size((64, 64), [255, 255, 255, 255]);
            atlas.flush_to_gpu(&device, pipes.atlas_bgl());
            let lcd_pipe = create_lcd_text_pipeline(
                &device,
                pipes.viewport_bg_layout(),
                pipes.atlas_bgl(),
                TextureFormat::Rgba8Unorm,
                &SPRITE_ATTRS,
                SPRITE_STRIDE,
            )
            .expect("lcd pipeline");

            let is_bgr = subpixel_lcd_is_bgr(
                TargetOpacityClass::OpaqueScanout,
                device.capabilities().dual_source_blending,
                layout,
            )
            .expect("eligible");
            let mut inst_bytes = Vec::with_capacity(SPRITE_STRIDE as usize);
            let fields = [
                [12.0_f32, 8.0, f32::from(ar.w), 0.0],
                [0.0, f32::from(ar.h), 0.0, if is_bgr { 1.0 } else { 0.0 }],
                ar.uv_tight(),
                [0.0, 0.0, 64.0, 64.0],
                fg,
            ];
            for v in fields {
                for f in v {
                    inst_bytes.extend_from_slice(&f.to_le_bytes());
                }
            }
            let vb = device
                .create_buffer(&BufferDescriptor {
                    label: Some("lcd vb"),
                    size: SPRITE_STRIDE,
                    usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                })
                .expect("vb");
            device.write_buffer(vb, 0, &inst_bytes).expect("write vb");

            let mut rec = device.create_command_recorder(Some("lcd draw"));
            let att = ColorAttachment {
                view: dst_view,
                load_op: LoadOp::Clear(ClearColor::WHITE),
                store_op: StoreOp::Store,
            };
            rec.begin_render_pass(&RenderPassDescriptor {
                label: Some("lcd pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class: TargetOpacityClass::OpaqueScanout,
            });
            rec.set_pipeline(lcd_pipe);
            rec.set_bind_slots(0, pipes.viewport_bg(), &[]);
            rec.set_bind_slots(
                1,
                atlas
                    .page_bind_group(AtlasPageKind::LcdRgba8, ar.page)
                    .expect("bg"),
                &[],
            );
            rec.set_vertex_buffer(0, vb, 0, None);
            rec.draw(0..4, 0..1);
            rec.end_render_pass();
            let cmd = device.finish_recorder(rec);
            device.submit(cmd).expect("submit lcd");

            let rb = device
                .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
                .expect("readback lcd");
            let mut out = Vec::with_capacity(64 * 64);
            for y in 0..64 {
                for x in 0..64 {
                    out.push(rb.pixel_4(x, y).expect("px"));
                }
            }
            device.destroy_buffer(vb);
            device.destroy_render_pipeline(lcd_pipe);
            drop(atlas);
            drop(pipes);
            device.destroy_texture_view(dst_view);
            device.destroy_texture(dst_tex);
            out
        };

        // 1. 纯红文字在 RGB 与 BGR 屏上内部实心笔画均必须严格保持纯红 `[255, 0, 0, 255]`，绝不反色变蓝！
        let red_rgb = render_with_layout(SubpixelLayout::Rgb, [1.0, 0.0, 0.0, 1.0]);
        let red_bgr = render_with_layout(SubpixelLayout::Bgr, [1.0, 0.0, 0.0, 1.0]);
        let count_pure_red = |pxs: &[[u8; 4]]| {
            pxs.iter()
                .filter(|p| p[0] > 240 && p[1] < 15 && p[2] < 15 && p[3] == 255)
                .count()
        };
        let count_pure_blue = |pxs: &[[u8; 4]]| {
            pxs.iter()
                .filter(|p| p[2] > 240 && p[0] < 15 && p[1] < 15)
                .count()
        };
        assert!(
            count_pure_red(&red_rgb) > 10,
            "RGB screen must keep solid red ink"
        );
        assert!(
            count_pure_red(&red_bgr) > 10,
            "BGR screen must keep solid red ink"
        );
        assert_eq!(
            count_pure_blue(&red_bgr),
            0,
            "BGR screen must NEVER invert red text to blue"
        );

        // 2. 黑字在白底上，RGB 与 BGR 屏的亚像素彩边镜像互换（R/B 边缘通道差异），且 Alpha 恒为 255。
        let black_rgb = render_with_layout(SubpixelLayout::Rgb, [0.0, 0.0, 0.0, 1.0]);
        let black_bgr = render_with_layout(SubpixelLayout::Bgr, [0.0, 0.0, 0.0, 1.0]);
        assert!(black_rgb.iter().all(|p| p[3] == 255));
        assert!(black_bgr.iter().all(|p| p[3] == 255));
        assert!(
            black_rgb
                .iter()
                .zip(black_bgr.iter())
                .any(|(a, b)| a[0] == b[2] && a[2] == b[0] && a[0] != a[2]),
            "BGR spatial coverage swizzle must mirror R/B subpixel fringes on black text"
        );
        assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
    }
}

//! 2D 常驻图像 GPU Mipmap 链生成器（`#![forbid(unsafe_code)]`）。
//!
//! 关键不变量：
//! - 常驻图像纹理始终保持 `TEXTURE_BINDING | COPY_DST`（无 `RENDER_ATTACHMENT` 标志），
//!   由可复用瞬态 `RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC` 暂存目标承载 2×2 双线性盒式降采样，
//!   再经 `copy_texture_region` 写入目标纹理的 `mip_level = k`；
//! - 帧内创建的单层 mip SRV 视图、绑定组及因尺寸扩容退下的旧暂存纹理统一推入暂存回收表，
//!   直至提交完成后经 [`MipDownsampleState::clear_ephemeral`] 或析构销毁，杜绝帧内提前释放 UAF；
//! - 严格子先父后析构：`ephemeral_bgs` → `ephemeral_views` → `retired_scratches` / `scratch` →
//!   `pipeline` → `bgl`。

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendMode, ClearColor, ColorAttachment, ColorTargetState, ColorWrites,
    CommandRecorder, Extent3d, LoadOp, Origin3d, PrimitiveTopology, RectU32, RenderDevice,
    RenderPassDescriptor, RenderPipelineDescriptor, RenderPipelineId, SamplerId,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, StoreOp, TargetOpacityClass, TextureCopyOrigin, TextureDescriptor,
    TextureFormat, TextureId, TextureUsages, TextureViewDescriptor, TextureViewId, ViewportRect,
};

use super::{PlatformDevice, RenderError, aot_shaders};

struct MipScratchTarget {
    texture: TextureId,
    view: TextureViewId,
    width: u32,
    height: u32,
}

/// 挂在 [`super::sdf_image::ImageTextureCache`] 内的惰性 GPU Mipmap 降采样管线与可复用暂存目标。
pub(super) struct MipDownsampleState {
    device: PlatformDevice,
    bgl: BindSlotLayoutId,
    pipeline: RenderPipelineId,
    scratch: Option<MipScratchTarget>,
    ephemeral_bgs: Vec<BindGroupId>,
    ephemeral_views: Vec<TextureViewId>,
    retired_scratches: Vec<(TextureId, TextureViewId)>,
}

impl Drop for MipDownsampleState {
    fn drop(&mut self) {
        self.clear_ephemeral();
        if let Some(s) = self.scratch.take() {
            self.device.destroy_texture_view(s.view);
            self.device.destroy_texture(s.texture);
        }
        self.device.destroy_render_pipeline(self.pipeline);
        self.device.destroy_bind_slot_layout(self.bgl);
    }
}

impl MipDownsampleState {
    pub(super) fn new(device: &PlatformDevice) -> Self {
        let bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui mip downsample bgl"),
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
                ],
            })
            .expect("mip downsample bgl");
        let pipeline = device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("zenui mip downsample pipeline"),
                bind_slot_layouts: &[bgl],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: Some("zenui mip downsample shader"),
                    source: ShaderSourcePayload::Aot(aot_shaders::MIP_DOWNSAMPLE.payload()),
                    vertex_entry: Some("vs_mip_down"),
                    fragment_entry: Some("fs_mip_down"),
                    compute_entry: None,
                    sha256: Some(aot_shaders::MIP_DOWNSAMPLE.artifact_sha256),
                },
                vertex_buffers: &[],
                topology: PrimitiveTopology::TriangleList,
                color_targets: &[ColorTargetState {
                    format: TextureFormat::Rgba8Unorm,
                    blend: BlendMode::Replace,
                    write_mask: ColorWrites::ALL,
                }],
                depth_stencil: None,
            })
            .expect("mip downsample pipeline");
        Self {
            device: device.clone(),
            bgl,
            pipeline,
            scratch: None,
            ephemeral_bgs: Vec::new(),
            ephemeral_views: Vec::new(),
            retired_scratches: Vec::new(),
        }
    }

    /// 帧提交完成后释放本帧降采样临时绑定组、单层 mip 视图与扩容退役的旧暂存目标。
    pub(super) fn clear_ephemeral(&mut self) {
        for bg in self.ephemeral_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
        for view in self.ephemeral_views.drain(..) {
            self.device.destroy_texture_view(view);
        }
        for (tex, view) in self.retired_scratches.drain(..) {
            self.device.destroy_texture_view(view);
            self.device.destroy_texture(tex);
        }
    }

    fn ensure_scratch(
        &mut self,
        need_w: u32,
        need_h: u32,
    ) -> Result<(TextureId, TextureViewId), RenderError> {
        let cur = self.scratch.as_ref().map(|s| (s.width, s.height));
        if let Some((cw, ch)) = cur
            && cw >= need_w
            && ch >= need_h
        {
            let s = self.scratch.as_ref().expect("checked");
            return Ok((s.texture, s.view));
        }
        let target_w = cur.map_or(need_w, |(cw, _)| cw.max(need_w));
        let target_h = cur.map_or(need_h, |(_, ch)| ch.max(need_h));
        let texture = self
            .device
            .create_texture(&TextureDescriptor::d2(
                Some("zenui mip downsample scratch"),
                target_w,
                target_h,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC,
            ))
            .map_err(|e| RenderError::Render {
                message: e.to_string(),
            })?;
        let view = match self
            .device
            .create_texture_view(texture, &TextureViewDescriptor::default())
        {
            Ok(v) => v,
            Err(e) => {
                self.device.destroy_texture(texture);
                return Err(RenderError::Render {
                    message: e.to_string(),
                });
            }
        };
        if let Some(old) = self.scratch.replace(MipScratchTarget {
            texture,
            view,
            width: target_w,
            height: target_h,
        }) {
            self.retired_scratches.push((old.texture, old.view));
        }
        Ok((texture, view))
    }

    /// 针对已完成 mip 0 上传的常驻 `Rgba8Unorm` 纹理录制 `1..mip_levels` 全链 GPU 盒式降采样。
    pub(super) fn record_mip_chain<R: CommandRecorder>(
        &mut self,
        texture: TextureId,
        base_width: u32,
        base_height: u32,
        mip_levels: u32,
        linear_sampler: SamplerId,
        recorder: &mut R,
    ) -> Result<(), RenderError> {
        if mip_levels <= 1 {
            return Ok(());
        }
        let first_w = (base_width >> 1).max(1);
        let first_h = (base_height >> 1).max(1);
        let (scratch_tex, scratch_view) = self.ensure_scratch(first_w, first_h)?;

        for dst_mip in 1..mip_levels {
            let dst_w = (base_width >> dst_mip).max(1);
            let dst_h = (base_height >> dst_mip).max(1);
            let src_view = self
                .device
                .create_texture_view(
                    texture,
                    &TextureViewDescriptor {
                        label: Some("zenui mip downsample src slice"),
                        dimension: None,
                        format: None,
                        base_mip_level: dst_mip - 1,
                        mip_level_count: Some(1),
                    },
                )
                .map_err(|e| RenderError::Render {
                    message: e.to_string(),
                })?;
            self.ephemeral_views.push(src_view);

            let src_bg = self
                .device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui mip downsample src bg"),
                    layout: self.bgl,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::TextureView(src_view),
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::Sampler(linear_sampler),
                        },
                    ],
                })
                .map_err(|e| RenderError::Render {
                    message: e.to_string(),
                })?;
            self.ephemeral_bgs.push(src_bg);

            let att = ColorAttachment {
                view: scratch_view,
                load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui mip downsample pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class: TargetOpacityClass::AlphaBearing,
            });
            recorder.set_pipeline(self.pipeline);
            recorder.set_viewport(ViewportRect {
                x: 0.0,
                y: 0.0,
                width: dst_w as f32,
                height: dst_h as f32,
                min_depth: 0.0,
                max_depth: 1.0,
            });
            recorder.set_scissor_rect(RectU32::new(0, 0, dst_w, dst_h));
            recorder.set_bind_slots(0, src_bg, &[]);
            recorder.draw(0..3, 0..1);
            recorder.end_render_pass();

            recorder.copy_texture_region(
                TextureCopyOrigin {
                    texture: scratch_tex,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                TextureCopyOrigin {
                    texture,
                    mip_level: dst_mip,
                    origin: Origin3d::ZERO,
                },
                Extent3d::d2(dst_w, dst_h),
            );
        }
        Ok(())
    }
}

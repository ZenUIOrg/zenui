//! Stage 4B-2：`SurfaceLease` 零拷贝外部表面（`<canvas>` / 3D / 硬件视频）端到端集成（`#![forbid(unsafe_code)]`）。
//!
//! 严格守住 ADR-0096 与 ADR-0097 外部纹理边界：
//! - 外部表面纹理永远不参与瞬态 Placed-Heap 物理内存别名（`!lease.is_transient_aliasable()`）；
//! - 每次消费前经 [`SurfaceLease::validate_for_consume`] 强校验租约有效位、[`DeviceEpoch`]（设备丢失立即失效）、
//!   同适配器 LUID 与 `source_crop` 合法边界；
//! - 跨队列共享围栏（`ExternalSyncKind::SharedFence { value }`）在录制前经 `RenderDevice::wait_fence` 同步；
//! - 复用原生 `sdf_image` 管线直接零拷贝采样，完整支持全部 [`ExternalAlphaMode`]、[`ExternalOrientation`]、
//!   `source_crop` 半纹素 UV 夹紧、四角解析圆角裁剪与 FP16 线性工作空间转换。

use std::collections::HashMap;

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BufferDescriptor, BufferId, BufferUsages, ColorAttachment, CommandRecorder, ExternalAlphaMode,
    ExternalOrientation, ExternalSyncKind, ExternalTextureDesc, ExternalTextureHandle, GpuError,
    LoadOp, RectU32, RenderDevice, RenderPassDescriptor, RenderPipelineId, StoreOp, SurfaceLease,
    TargetOpacityClass, TextureFormat, TextureViewId,
};

use crate::layout::geometry::Rect;
use crate::paint::superellipse::pack_corner_p_pair;

use super::PlatformDevice;
use super::RenderError;
use super::atlas_pool::SharedAtlasSamplers;
use super::clip_mask::{
    DummyWhiteMask, VIEWPORT_UNIFORM_SIZE, create_viewport_bgl, pack_viewport_uniform_full,
};
use super::sdf_image::{
    IMAGE_STRIDE, ImageInstance, create_image_bind_group_layout, create_image_pipeline,
    external_source_is_linear, external_uv_and_clamp, pack_image,
    validate_external_surface_color_space, validate_external_surface_format,
};

/// 跨队列共享围栏等待超时上限（毫秒）。
pub(super) const EXTERNAL_FENCE_TIMEOUT_MS: u32 = 2_000;

/// 单次零拷贝外部表面绘制描述（供 `<canvas>` / 3D / 硬件视频叶节点提交）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExternalSurfaceDraw {
    /// 经过设备登记且绑带设备纪元与适配器 LUID 的外部表面租约。
    pub lease: SurfaceLease,
    /// 目标物理像素绘制矩形。
    pub dst_rect: Rect,
    /// 目标物理像素裁剪矩形。
    pub clip_rect: Rect,
    /// 四角物理像素圆角半径 `[tl, tr, br, bl]`（全零为直角矩形）。
    pub corner_radii: [f32; 4],
    /// 不透明度 `[0.0, 1.0]`。
    pub opacity: f32,
    /// 为 `true` 时使用双线性过滤，为 `false` 时使用最近邻采样。
    pub linear_filter: bool,
}

struct RegisteredExternalEntry {
    handle: ExternalTextureHandle,
    view_id: TextureViewId,
    desc: ExternalTextureDesc,
    bind_group: Option<BindGroupId>,
}

/// 挂在 [`super::GpuRenderer`] 内的零拷贝外部表面注册表与独立绘制管线。
pub(super) struct ExternalSurfaceRegistry {
    device: PlatformDevice,
    format: TextureFormat,
    vp_bgl: BindSlotLayoutId,
    tex_bgl: BindSlotLayoutId,
    pipeline: Option<RenderPipelineId>,
    dummy_mask: DummyWhiteMask,
    dummy_clip_chain: BufferId,
    vp_buf: BufferId,
    vp_bg: BindGroupId,
    vp_stride: u32,
    vp_capacity: u64,
    vp_cursor: usize,
    retired_vp_chunks: Vec<(BufferId, BindGroupId)>,
    inst_buf: BufferId,
    inst_capacity: u64,
    inst_cursor: usize,
    retired_inst_bufs: Vec<BufferId>,
    entries: HashMap<u64, RegisteredExternalEntry>,
}

impl ExternalSurfaceRegistry {
    pub(super) fn new(device: &PlatformDevice, format: TextureFormat) -> Self {
        let vp_bgl = create_viewport_bgl(device);
        let tex_bgl = create_image_bind_group_layout(device);
        let dummy_mask = DummyWhiteMask::new(device);
        let dummy_clip_chain = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui ext surface dummy clip chain"),
                size: 64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            })
            .expect("ext surface dummy clip chain");
        let align = device
            .capabilities()
            .min_uniform_buffer_offset_alignment
            .max(256);
        let vp_stride = (VIEWPORT_UNIFORM_SIZE as u32).next_multiple_of(align);
        let vp_capacity = u64::from(vp_stride) * 16;
        let vp_buf = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui ext surface vp buf"),
                size: vp_capacity,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("ext surface vp buf");
        let vp_bg = Self::create_vp_bg(device, vp_bgl, vp_buf, dummy_mask.view(), dummy_clip_chain);
        let inst_capacity = IMAGE_STRIDE * 16;
        let inst_buf = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui ext surface inst buf"),
                size: inst_capacity,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            })
            .expect("ext surface inst buf");

        Self {
            device: device.clone(),
            format,
            vp_bgl,
            tex_bgl,
            pipeline: None,
            dummy_mask,
            dummy_clip_chain,
            vp_buf,
            vp_bg,
            vp_stride,
            vp_capacity,
            vp_cursor: 0,
            retired_vp_chunks: Vec::new(),
            inst_buf,
            inst_capacity,
            inst_cursor: 0,
            retired_inst_bufs: Vec::new(),
            entries: HashMap::new(),
        }
    }

    fn create_vp_bg(
        device: &PlatformDevice,
        vp_bgl: BindSlotLayoutId,
        vp_buf: BufferId,
        mask_view: TextureViewId,
        clip_chain: BufferId,
    ) -> BindGroupId {
        device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui ext surface vp bg"),
                layout: vp_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: vp_buf,
                            offset: 0,
                            size: Some(VIEWPORT_UNIFORM_SIZE),
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::TextureView(mask_view),
                    },
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::Buffer {
                            buffer: clip_chain,
                            offset: 0,
                            size: None,
                        },
                    },
                ],
            })
            .expect("ext surface vp bg")
    }

    /// 重建与目标格式匹配的 `sdf_image` 管线（`resize` 改格式时调用）。
    pub(super) fn set_format(&mut self, format: TextureFormat) {
        if self.format != format {
            if let Some(p) = self.pipeline.take() {
                self.device.destroy_render_pipeline(p);
            }
            self.format = format;
        }
    }

    /// 在当前设备上登记外部 GPU 纹理视图并返回绑定当前纪元与适配器 LUID 的 [`SurfaceLease`]。
    pub(super) fn register_lease(
        &mut self,
        view_id: TextureViewId,
        desc: ExternalTextureDesc,
        owner_generation: u64,
        committed_serial: u64,
    ) -> Result<SurfaceLease, GpuError> {
        validate_external_surface_color_space(desc.color_space)?;
        validate_external_surface_format(desc.format)?;
        if desc.source_crop.is_some()
            && self.device.texture_view_mip_levels(view_id).unwrap_or(1) > 1
        {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from(
                    "cropped external surface view must target a single mip level to prevent mip bleed",
                ),
            });
        }
        let handle = self.device.register_external_texture_view(desc, view_id)?;
        let lease = SurfaceLease::new(
            handle,
            owner_generation,
            committed_serial,
            self.device.adapter_luid(),
            desc,
        );
        // 登记即立即校验维度与 `source_crop`，拒绝非法外部描述符进入注册表。
        if let Err(err) =
            lease.validate_for_consume(self.device.epoch(), self.device.adapter_luid())
        {
            self.device.unregister_external_texture(handle);
            return Err(err);
        }
        self.entries.insert(
            handle.id(),
            RegisteredExternalEntry {
                handle,
                view_id,
                desc,
                bind_group: None,
            },
        );
        Ok(lease)
    }

    /// 撤销并注销一个外部表面租约对应的设备句柄与绑定组。
    pub(super) fn unregister_lease(&mut self, handle: ExternalTextureHandle) {
        let matches = self
            .entries
            .get(&handle.id())
            .is_some_and(|e| e.handle == handle);
        if matches && let Some(mut entry) = self.entries.remove(&handle.id()) {
            if let Some(bg) = entry.bind_group.take() {
                self.device.destroy_bind_group(bg);
            }
            self.device.unregister_external_texture(entry.handle);
        }
    }

    /// 提交后复位帧内单调槽位并释放超容退役缓冲。
    pub(super) fn clear_ephemeral_bgs(&mut self) {
        for (buf, bg) in self.retired_vp_chunks.drain(..) {
            self.device.destroy_bind_group(bg);
            self.device.destroy_buffer(buf);
        }
        for buf in self.retired_inst_bufs.drain(..) {
            self.device.destroy_buffer(buf);
        }
        self.vp_cursor = 0;
        self.inst_cursor = 0;
    }

    fn reserve_vp_slot(&mut self) -> usize {
        let end = self.vp_cursor.saturating_add(1);
        let needed = u64::from(self.vp_stride).saturating_mul(end as u64);
        if needed <= self.vp_capacity {
            let slot = self.vp_cursor;
            self.vp_cursor = end;
            return slot;
        }
        let next_cap = self
            .vp_capacity
            .saturating_mul(2)
            .max(u64::from(self.vp_stride))
            .next_power_of_two();
        let new_buf = self
            .device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui ext surface vp buf"),
                size: next_cap,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("ext surface vp grow");
        let new_bg = Self::create_vp_bg(
            &self.device,
            self.vp_bgl,
            new_buf,
            self.dummy_mask.view(),
            self.dummy_clip_chain,
        );
        let old_buf = std::mem::replace(&mut self.vp_buf, new_buf);
        let old_bg = std::mem::replace(&mut self.vp_bg, new_bg);
        self.retired_vp_chunks.push((old_buf, old_bg));
        self.vp_capacity = next_cap;
        self.vp_cursor = 1;
        0
    }

    fn reserve_inst_slot(&mut self) -> usize {
        let end = self.inst_cursor.saturating_add(1);
        let needed = IMAGE_STRIDE.saturating_mul(end as u64);
        if needed <= self.inst_capacity {
            let slot = self.inst_cursor;
            self.inst_cursor = end;
            return slot;
        }
        let next_cap = self
            .inst_capacity
            .saturating_mul(2)
            .max(IMAGE_STRIDE)
            .next_power_of_two();
        let new_buf = self
            .device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui ext surface inst buf"),
                size: next_cap,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            })
            .expect("ext surface inst grow");
        let old_buf = std::mem::replace(&mut self.inst_buf, new_buf);
        self.retired_inst_bufs.push(old_buf);
        self.inst_capacity = next_cap;
        self.inst_cursor = 1;
        0
    }

    /// 零拷贝录制一张已登记外部表面租约到 `dst_view`（严格校验纪元、同适配器 LUID、围栏与非自别名）。
    pub(super) fn encode<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        dst_view: TextureViewId,
        dst_size: (u32, u32),
        samplers: &SharedAtlasSamplers,
        draw: &ExternalSurfaceDraw,
    ) -> Result<(), RenderError> {
        // 1. 强校验租约有效位、非瞬态别名不变量、设备纪元、同适配器 LUID、色彩空间、`source_crop` 与目标视图格式。
        debug_assert!(!draw.lease.is_transient_aliasable());
        validate_external_surface_color_space(draw.lease.desc().color_space).map_err(|e| {
            RenderError::Render {
                message: e.to_string(),
            }
        })?;
        draw.lease
            .validate_for_consume(self.device.epoch(), self.device.adapter_luid())
            .map_err(|e| RenderError::Render {
                message: e.to_string(),
            })?;
        let handle = draw.lease.handle();
        if !self.device.is_external_texture_valid(handle) {
            return Err(RenderError::Render {
                message: String::from("external texture handle is no longer valid on device"),
            });
        }
        let Some((dst_fmt, dst_tex_w, dst_tex_h)) = self.device.texture_view_info(dst_view) else {
            return Err(RenderError::Render {
                message: format!("unknown target texture view id {}", dst_view.raw()),
            });
        };
        if dst_fmt != self.format {
            return Err(RenderError::Render {
                message: format!(
                    "external surface target format {:?} does not match renderer format {:?}",
                    dst_fmt, self.format
                ),
            });
        }
        let desc = draw.lease.desc();
        // 先完成全部本地注册表、非自别名与底层视图存活校验，避免非法调用卡在围栏等待上。
        {
            let Some(entry) = self.entries.get(&handle.id()) else {
                return Err(RenderError::Render {
                    message: String::from("external surface handle not registered in renderer"),
                });
            };
            if entry.handle != handle {
                return Err(RenderError::Render {
                    message: String::from("external surface handle generation mismatch"),
                });
            }
            if entry.view_id == dst_view {
                return Err(RenderError::Render {
                    message: String::from(
                        "external surface cannot alias its own render target view",
                    ),
                });
            }
            if entry.desc != desc {
                return Err(RenderError::Render {
                    message: String::from("surface lease descriptor diverged from registered view"),
                });
            }
            if self.device.texture_view_info(entry.view_id).is_none() {
                return Err(RenderError::Render {
                    message: String::from("external surface backing texture view was destroyed"),
                });
            }
            if desc.source_crop.is_some()
                && self
                    .device
                    .texture_view_mip_levels(entry.view_id)
                    .unwrap_or(1)
                    > 1
            {
                return Err(RenderError::Render {
                    message: String::from(
                        "cropped external surface view must target a single mip level to prevent mip bleed",
                    ),
                });
            }
        }
        // 2. 跨队列共享围栏同步（仅当生产者指定 `SharedFence { value }` 时等待到达）。
        if let ExternalSyncKind::SharedFence { value } = desc.sync
            && value > 0
        {
            let ready = self
                .device
                .wait_fence(value, EXTERNAL_FENCE_TIMEOUT_MS)
                .map_err(|e| RenderError::Render {
                    message: e.to_string(),
                })?;
            if !ready {
                return Err(RenderError::Render {
                    message: format!("external surface shared fence {value} timed out"),
                });
            }
        }

        if dst_size.0 == 0 || dst_size.1 == 0 {
            return Ok(());
        }

        let entry = self
            .entries
            .get_mut(&handle.id())
            .expect("entry validated above");
        let view_mips = self
            .device
            .texture_view_mip_levels(entry.view_id)
            .unwrap_or(1);
        let tex_bg = match entry.bind_group {
            Some(bg) => bg,
            None => {
                let bg = self
                    .device
                    .create_bind_group(&BindGroupDescriptor {
                        label: Some("zenui ext surface tex bg"),
                        layout: self.tex_bgl,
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
                    .map_err(|e| RenderError::Render {
                        message: e.to_string(),
                    })?;
                entry.bind_group = Some(bg);
                bg
            }
        };

        let opacity = if draw.opacity.is_finite() {
            draw.opacity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if opacity <= 0.0
            || !(draw.dst_rect.x.is_finite()
                && draw.dst_rect.y.is_finite()
                && draw.dst_rect.width.is_finite()
                && draw.dst_rect.height.is_finite()
                && draw.clip_rect.x.is_finite()
                && draw.clip_rect.y.is_finite()
                && draw.clip_rect.width.is_finite()
                && draw.clip_rect.height.is_finite())
            || draw.dst_rect.width <= 0.0
            || draw.dst_rect.height <= 0.0
            || draw.clip_rect.width <= 0.0
            || draw.clip_rect.height <= 0.0
        {
            return Ok(());
        }
        let d_bounds = [
            draw.dst_rect.x,
            draw.dst_rect.y,
            draw.dst_rect.right(),
            draw.dst_rect.bottom(),
        ];
        let eff_w = dst_size.0.min(dst_tex_w);
        let eff_h = dst_size.1.min(dst_tex_h);
        let c_bounds = [
            draw.clip_rect.x.max(0.0),
            draw.clip_rect.y.max(0.0),
            draw.clip_rect.right().min(eff_w as f32),
            draw.clip_rect.bottom().min(eff_h as f32),
        ];
        let vis_x0 = d_bounds[0].max(c_bounds[0]);
        let vis_y0 = d_bounds[1].max(c_bounds[1]);
        let vis_x1 = d_bounds[2].min(c_bounds[2]);
        let vis_y1 = d_bounds[3].min(c_bounds[3]);
        if !(vis_x1 > vis_x0 && vis_y1 > vis_y0) {
            return Ok(());
        }

        // 3. 计算 `source_crop` 归一化 UV 与半纹素夹紧边界（防止邻像素/槽位渗色）。
        let (uv_rect, uv_clamp) = external_uv_and_clamp(desc.width, desc.height, desc.source_crop);

        let alpha_code = match desc.alpha_mode {
            ExternalAlphaMode::Premultiplied => 0.0_f32,
            ExternalAlphaMode::Straight => 1.0_f32,
            ExternalAlphaMode::Opaque => 2.0_f32,
        };
        let source_is_linear = external_source_is_linear(desc);
        let alpha_encoded = alpha_code + if source_is_linear { 4.0 } else { 0.0 };
        let orient_code = match desc.orientation {
            ExternalOrientation::TopLeft => 0.0_f32,
            ExternalOrientation::BottomLeft => 1.0_f32,
            ExternalOrientation::Rotate90 => 2.0_f32,
            ExternalOrientation::Rotate180 => 3.0_f32,
            ExternalOrientation::Rotate270 => 4.0_f32,
        };
        let raw_radii = draw
            .corner_radii
            .map(|r| if r.is_finite() { r.max(0.0) } else { 0.0 });
        let bw = (d_bounds[2] - d_bounds[0]).max(0.0);
        let bh = (d_bounds[3] - d_bounds[1]).max(0.0);
        let mut r_scale = 1.0_f64;
        for (sum, side) in [
            (
                f64::from(raw_radii[0]) + f64::from(raw_radii[1]),
                f64::from(bw),
            ),
            (
                f64::from(raw_radii[3]) + f64::from(raw_radii[2]),
                f64::from(bw),
            ),
            (
                f64::from(raw_radii[0]) + f64::from(raw_radii[3]),
                f64::from(bh),
            ),
            (
                f64::from(raw_radii[1]) + f64::from(raw_radii[2]),
                f64::from(bh),
            ),
        ] {
            if sum > side && sum > 0.0 {
                r_scale = r_scale.min(side / sum);
            }
        }
        let radii = raw_radii.map(|r| (f64::from(r) * r_scale) as f32);
        let cp = radii.map(|r| if r > 1e-6 { 2.0_f32 } else { 0.0_f32 });
        let filter_mode = if !draw.linear_filter {
            0.0_f32
        } else if desc.source_crop.is_some() || view_mips <= 1 {
            1.0_f32
        } else {
            2.0_f32
        };
        let inst = ImageInstance {
            texture_id: handle.id(),
            bounds: d_bounds,
            clip_rect: c_bounds,
            content_bounds: d_bounds,
            radii,
            uv_rect,
            params: [filter_mode, alpha_encoded, orient_code, opacity],
            uv_clamp,
            radii_y: radii,
            shape_clip: [
                0,
                0,
                pack_corner_p_pair(cp[0], cp[1]),
                pack_corner_p_pair(cp[2], cp[3]),
            ],
        };

        let vp_slot = self.reserve_vp_slot();
        // `Bgra8UnormSrgb` 渲染目标由硬件写出时自动执行 linear -> sRGB 编码，着色器需输出线性 RGB。
        let shader_target_fmt = if self.format.is_srgb() {
            TextureFormat::Rgba16Float
        } else {
            self.format
        };
        let vp_bytes = pack_viewport_uniform_full(
            dst_tex_w,
            dst_tex_h,
            [0, 0, 0, 0],
            [0.0, 0.0],
            0,
            None,
            shader_target_fmt,
        );
        self.device
            .write_buffer(
                self.vp_buf,
                (vp_slot as u64) * u64::from(self.vp_stride),
                &vp_bytes,
            )
            .expect("ext surface vp write");

        let inst_slot = self.reserve_inst_slot();
        let mut inst_bytes = Vec::with_capacity(IMAGE_STRIDE as usize);
        pack_image(&mut inst_bytes, inst);
        self.device
            .write_buffer(
                self.inst_buf,
                (inst_slot as u64) * IMAGE_STRIDE,
                &inst_bytes,
            )
            .expect("ext surface inst write");

        let pipe = *self.pipeline.get_or_insert_with(|| {
            create_image_pipeline(&self.device, self.vp_bgl, self.tex_bgl, self.format)
        });
        let sc_x0 = vis_x0.floor().max(0.0) as u32;
        let sc_y0 = vis_y0.floor().max(0.0) as u32;
        let sc_x1 = vis_x1.ceil().min(eff_w as f32) as u32;
        let sc_y1 = vis_y1.ceil().min(eff_h as f32) as u32;
        if sc_x1 <= sc_x0 || sc_y1 <= sc_y0 {
            return Ok(());
        }

        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui external surface lease pass"),
            color_attachments: &[ColorAttachment {
                view: dst_view,
                load_op: LoadOp::Load,
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        });
        recorder.set_pipeline(pipe);
        recorder.set_scissor_rect(RectU32::new(sc_x0, sc_y0, sc_x1 - sc_x0, sc_y1 - sc_y0));
        recorder.set_bind_slots(0, self.vp_bg, &[(vp_slot as u32) * self.vp_stride]);
        recorder.set_bind_slots(1, tex_bg, &[]);
        recorder.set_vertex_buffer(0, self.inst_buf, (inst_slot as u64) * IMAGE_STRIDE, None);
        recorder.draw(0..4, 0..1);
        recorder.end_render_pass();
        Ok(())
    }
}

impl Drop for ExternalSurfaceRegistry {
    fn drop(&mut self) {
        self.clear_ephemeral_bgs();
        for (_, mut entry) in self.entries.drain() {
            if let Some(bg) = entry.bind_group.take() {
                self.device.destroy_bind_group(bg);
            }
            self.device.unregister_external_texture(entry.handle);
        }
        if let Some(p) = self.pipeline.take() {
            self.device.destroy_render_pipeline(p);
        }
        self.device.destroy_bind_group(self.vp_bg);
        self.device.destroy_buffer(self.vp_buf);
        self.device.destroy_buffer(self.inst_buf);
        self.device.destroy_buffer(self.dummy_clip_chain);
        self.device.destroy_bind_slot_layout(self.vp_bgl);
        self.device.destroy_bind_slot_layout(self.tex_bgl);
    }
}

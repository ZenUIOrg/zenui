//! GPU-Driven 无限画布计算剔除与 Tier-0 实例化直接绘制引擎（`#![forbid(unsafe_code)]`）。
//!
//! 将 [`InfiniteCanvasScene`] 节点一次性上传至 GPU 存储缓冲后，单命令缓冲依次执行计算剔除
//! （`canvas_cull.wgsl`）、显式 `UnorderedAccess -> VertexOrConstantBuffer` 屏障与 Tier-0
//! `sdf_quad` 实例化绘制，纯平移/缩放帧零 CPU 节点重传、零 CPU 回读；全部 GPU 资源在 `Drop`
//! 时按逆序销毁，严格满足 `LiveResourceCounts::ZERO` 零泄漏契约。

use std::collections::HashMap;

use zenui_gpu::{
    BarrierResource, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, BindingSlotKind, BufferDescriptor, BufferId, BufferUsages, ColorAttachment,
    CommandRecorder, ComputePassDescriptor, ComputePipelineDescriptor, ComputePipelineId, GpuError,
    LoadOp, RectU32, RenderDevice, RenderPassDescriptor, RenderPipelineId, ResourceBarrier,
    ResourceState, ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, TargetOpacityClass, TextureFormat,
    TextureViewId, ViewportRect,
};

use super::super::PlatformDevice;
use super::super::aot_shaders;
use super::super::clip_chain::CLIP_CHAIN_NODE_STRIDE;
use super::super::clip_mask::{
    DummyWhiteMask, VIEWPORT_UNIFORM_SIZE, create_viewport_bgl, pack_viewport_uniform_full,
};
use super::super::sdf_pipeline::{
    QUAD_STRIDE, QuadKind, create_clear_pipeline, create_quad_pipeline_with_depth,
    premul_clear_color_for_format,
};
use super::{
    CULL_UNIFORM_SIZE, CULL_WORKGROUP_SIZE, CanvasGpuCullReadback, CanvasGpuRenderStats,
    GPU_CANVAS_NODE_STRIDE, InfiniteCanvasCamera, InfiniteCanvasScene, MAX_CANVAS_NODES,
};

/// GPU-Driven 无限画布计算剔除与 Tier-0 实例化直接绘制引擎。
pub struct InfiniteCanvasGpuEngine {
    device: PlatformDevice,
    cull_bgl: BindSlotLayoutId,
    cull_pipeline: ComputePipelineId,
    cull_uniform_buf: BufferId,
    vp_bgl: BindSlotLayoutId,
    vp_uniform_buf: BufferId,
    _dummy_mask: DummyWhiteMask,
    dummy_clip_chain_buf: BufferId,
    vp_bg: BindGroupId,
    quad_pipelines: HashMap<TextureFormat, RenderPipelineId>,
    clear_pipelines: HashMap<TextureFormat, RenderPipelineId>,
    uploaded_node_count: usize,
    buffer_node_capacity: usize,
    in_nodes_buf: Option<BufferId>,
    out_vis_buf: Option<BufferId>,
    out_quads_buf: Option<BufferId>,
    cull_bg: Option<BindGroupId>,
    direct_quads_buf: Option<BufferId>,
    direct_quads_cap: u64,
}

impl Drop for InfiniteCanvasGpuEngine {
    fn drop(&mut self) {
        if let Some(bg) = self.cull_bg.take() {
            self.device.destroy_bind_group(bg);
        }
        if let Some(b) = self.in_nodes_buf.take() {
            self.device.destroy_buffer(b);
        }
        if let Some(b) = self.out_vis_buf.take() {
            self.device.destroy_buffer(b);
        }
        if let Some(b) = self.out_quads_buf.take() {
            self.device.destroy_buffer(b);
        }
        if let Some(b) = self.direct_quads_buf.take() {
            self.device.destroy_buffer(b);
        }
        for (_, p) in self.quad_pipelines.drain() {
            self.device.destroy_render_pipeline(p);
        }
        for (_, p) in self.clear_pipelines.drain() {
            self.device.destroy_render_pipeline(p);
        }
        self.device.destroy_bind_group(self.vp_bg);
        self.device.destroy_buffer(self.dummy_clip_chain_buf);
        self.device.destroy_buffer(self.vp_uniform_buf);
        self.device.destroy_bind_slot_layout(self.vp_bgl);
        self.device.destroy_buffer(self.cull_uniform_buf);
        self.device.destroy_compute_pipeline(self.cull_pipeline);
        self.device.destroy_bind_slot_layout(self.cull_bgl);
    }
}

impl InfiniteCanvasGpuEngine {
    /// 在给定原生 GPU 设备上初始化计算剔除管线与共享视口资源。
    pub fn new(device: PlatformDevice) -> Result<Self, GpuError> {
        let cull_bgl = device.create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("zenui infinite canvas cull bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: false,
                        min_size: CULL_UNIFORM_SIZE,
                    },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer {
                        min_size: GPU_CANVAS_NODE_STRIDE,
                    },
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::StorageBuffer { min_size: 4 },
                },
                StaticBindSlotEntry {
                    binding: 3,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::StorageBuffer {
                        min_size: QUAD_STRIDE,
                    },
                },
            ],
        })?;

        let cull_shader = &aot_shaders::CANVAS_CULL;
        let cull_pipeline = match device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("zenui infinite canvas cull pipeline"),
            bind_slot_layouts: &[cull_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui canvas_cull"),
                source: ShaderSourcePayload::Aot(cull_shader.payload()),
                vertex_entry: None,
                fragment_entry: None,
                compute_entry: Some("cs_cull"),
                sha256: Some(cull_shader.artifact_sha256),
            },
        }) {
            Ok(p) => p,
            Err(err) => {
                device.destroy_bind_slot_layout(cull_bgl);
                return Err(err);
            }
        };

        let cull_uniform_buf = match device.create_buffer(&BufferDescriptor {
            label: Some("zenui canvas cull uniform"),
            size: 256,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        }) {
            Ok(b) => b,
            Err(err) => {
                device.destroy_compute_pipeline(cull_pipeline);
                device.destroy_bind_slot_layout(cull_bgl);
                return Err(err);
            }
        };

        let vp_bgl = create_viewport_bgl(&device);
        let vp_uniform_buf = match device.create_buffer(&BufferDescriptor {
            label: Some("zenui canvas viewport uniform"),
            size: 256,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        }) {
            Ok(b) => b,
            Err(err) => {
                device.destroy_bind_slot_layout(vp_bgl);
                device.destroy_buffer(cull_uniform_buf);
                device.destroy_compute_pipeline(cull_pipeline);
                device.destroy_bind_slot_layout(cull_bgl);
                return Err(err);
            }
        };
        let dummy_mask = DummyWhiteMask::new(&device);
        let dummy_clip_chain_buf = match device.create_buffer(&BufferDescriptor {
            label: Some("zenui canvas dummy clip chain"),
            size: CLIP_CHAIN_NODE_STRIDE,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        }) {
            Ok(b) => b,
            Err(err) => {
                drop(dummy_mask);
                device.destroy_buffer(vp_uniform_buf);
                device.destroy_bind_slot_layout(vp_bgl);
                device.destroy_buffer(cull_uniform_buf);
                device.destroy_compute_pipeline(cull_pipeline);
                device.destroy_bind_slot_layout(cull_bgl);
                return Err(err);
            }
        };
        if let Err(err) = device.write_buffer(
            dummy_clip_chain_buf,
            0,
            &[0u8; CLIP_CHAIN_NODE_STRIDE as usize],
        ) {
            device.destroy_buffer(dummy_clip_chain_buf);
            drop(dummy_mask);
            device.destroy_buffer(vp_uniform_buf);
            device.destroy_bind_slot_layout(vp_bgl);
            device.destroy_buffer(cull_uniform_buf);
            device.destroy_compute_pipeline(cull_pipeline);
            device.destroy_bind_slot_layout(cull_bgl);
            return Err(err);
        }
        let vp_bg = match device.create_bind_group(&BindGroupDescriptor {
            label: Some("zenui canvas viewport bg"),
            layout: vp_bgl,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: vp_uniform_buf,
                        offset: 0,
                        size: Some(VIEWPORT_UNIFORM_SIZE),
                    },
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::TextureView(dummy_mask.view()),
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Buffer {
                        buffer: dummy_clip_chain_buf,
                        offset: 0,
                        size: Some(CLIP_CHAIN_NODE_STRIDE),
                    },
                },
            ],
        }) {
            Ok(bg) => bg,
            Err(err) => {
                device.destroy_buffer(dummy_clip_chain_buf);
                drop(dummy_mask);
                device.destroy_buffer(vp_uniform_buf);
                device.destroy_bind_slot_layout(vp_bgl);
                device.destroy_buffer(cull_uniform_buf);
                device.destroy_compute_pipeline(cull_pipeline);
                device.destroy_bind_slot_layout(cull_bgl);
                return Err(err);
            }
        };

        Ok(Self {
            device,
            cull_bgl,
            cull_pipeline,
            cull_uniform_buf,
            vp_bgl,
            vp_uniform_buf,
            _dummy_mask: dummy_mask,
            dummy_clip_chain_buf,
            vp_bg,
            quad_pipelines: HashMap::new(),
            clear_pipelines: HashMap::new(),
            uploaded_node_count: 0,
            buffer_node_capacity: 0,
            in_nodes_buf: None,
            out_vis_buf: None,
            out_quads_buf: None,
            cull_bg: None,
            direct_quads_buf: None,
            direct_quads_cap: 0,
        })
    }

    /// 当前已上传至 GPU 的画布节点数。
    #[must_use]
    pub const fn uploaded_node_count(&self) -> usize {
        self.uploaded_node_count
    }

    /// 将整张无限画布节点数据一次性上传至 GPU 存储缓冲；后续纯平移/缩放帧无需重复上传节点。
    pub fn upload_scene(&mut self, scene: &InfiniteCanvasScene) -> Result<(), GpuError> {
        let count = scene.len();
        if count > MAX_CANVAS_NODES {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "infinite canvas node count {count} exceeds single-dispatch max {MAX_CANVAS_NODES}"
                ),
            });
        }
        if count == 0 {
            self.uploaded_node_count = 0;
            return Ok(());
        }

        if count > self.buffer_node_capacity || self.cull_bg.is_none() {
            let new_cap = count.next_power_of_two().clamp(64, MAX_CANVAS_NODES);
            self.uploaded_node_count = 0;
            self.buffer_node_capacity = 0;
            if let Some(bg) = self.cull_bg.take() {
                self.device.destroy_bind_group(bg);
            }
            if let Some(b) = self.in_nodes_buf.take() {
                self.device.destroy_buffer(b);
            }
            if let Some(b) = self.out_vis_buf.take() {
                self.device.destroy_buffer(b);
            }
            if let Some(b) = self.out_quads_buf.take() {
                self.device.destroy_buffer(b);
            }

            let in_nodes_buf = self.device.create_buffer(&BufferDescriptor {
                label: Some("zenui canvas in_nodes"),
                size: (new_cap as u64) * GPU_CANVAS_NODE_STRIDE,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            })?;
            let out_vis_buf = match self.device.create_buffer(&BufferDescriptor {
                label: Some("zenui canvas out_vis"),
                size: (new_cap as u64) * 4,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            }) {
                Ok(b) => b,
                Err(err) => {
                    self.device.destroy_buffer(in_nodes_buf);
                    return Err(err);
                }
            };
            let out_quads_buf = match self.device.create_buffer(&BufferDescriptor {
                label: Some("zenui canvas out_quads"),
                size: (new_cap as u64) * QUAD_STRIDE,
                usage: BufferUsages::STORAGE | BufferUsages::VERTEX | BufferUsages::COPY_SRC,
            }) {
                Ok(b) => b,
                Err(err) => {
                    self.device.destroy_buffer(out_vis_buf);
                    self.device.destroy_buffer(in_nodes_buf);
                    return Err(err);
                }
            };
            let cull_bg = match self.device.create_bind_group(&BindGroupDescriptor {
                label: Some("zenui canvas cull bg"),
                layout: self.cull_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: self.cull_uniform_buf,
                            offset: 0,
                            size: Some(CULL_UNIFORM_SIZE),
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::Buffer {
                            buffer: in_nodes_buf,
                            offset: 0,
                            size: Some((new_cap as u64) * GPU_CANVAS_NODE_STRIDE),
                        },
                    },
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::Buffer {
                            buffer: out_vis_buf,
                            offset: 0,
                            size: Some((new_cap as u64) * 4),
                        },
                    },
                    BindSlotEntry {
                        binding: 3,
                        resource: BindSlotResource::Buffer {
                            buffer: out_quads_buf,
                            offset: 0,
                            size: Some((new_cap as u64) * QUAD_STRIDE),
                        },
                    },
                ],
            }) {
                Ok(bg) => bg,
                Err(err) => {
                    self.device.destroy_buffer(out_quads_buf);
                    self.device.destroy_buffer(out_vis_buf);
                    self.device.destroy_buffer(in_nodes_buf);
                    return Err(err);
                }
            };
            self.in_nodes_buf = Some(in_nodes_buf);
            self.out_vis_buf = Some(out_vis_buf);
            self.out_quads_buf = Some(out_quads_buf);
            self.cull_bg = Some(cull_bg);
            self.buffer_node_capacity = new_cap;
        }

        let packed = scene.pack_gpu_nodes();
        self.device
            .write_buffer(self.in_nodes_buf.expect("allocated"), 0, &packed)?;
        self.uploaded_node_count = count;
        Ok(())
    }

    /// 派发 GPU 计算剔除并回读全量 `out_vis` 与 `out_quads`（供 100,000 节点语义 Oracle 对拍验收）。
    pub fn dispatch_cull_and_readback(
        &mut self,
        camera: &InfiniteCanvasCamera,
        is_linear_fp16: bool,
    ) -> Result<CanvasGpuCullReadback, GpuError> {
        let _ = camera.validate()?;
        if self.uploaded_node_count == 0 {
            return Ok(CanvasGpuCullReadback {
                vis_flags: Vec::new(),
                quad_bytes: Vec::new(),
                visible_count: 0,
            });
        }
        let count_u32 = self.uploaded_node_count as u32;
        let ubo = camera.pack_cull_uniform(count_u32, is_linear_fp16);
        self.device.write_buffer(self.cull_uniform_buf, 0, &ubo)?;

        let groups = count_u32.div_ceil(CULL_WORKGROUP_SIZE);
        let cull_bg = self.cull_bg.expect("cull bind group");
        let mut rec = self
            .device
            .create_command_recorder(Some("zenui canvas cull readback"));
        rec.begin_compute_pass(&ComputePassDescriptor {
            label: Some("zenui canvas cs_cull"),
        });
        rec.set_compute_pipeline(self.cull_pipeline);
        rec.set_bind_slots(0, cull_bg, &[]);
        rec.dispatch(groups, 1, 1);
        rec.end_compute_pass();
        self.device.submit(self.device.finish_recorder(rec))?;

        let vis_raw = self.device.readback_buffer(
            self.out_vis_buf.expect("out_vis"),
            0,
            (self.uploaded_node_count as u64) * 4,
        )?;
        let quad_bytes = self.device.readback_buffer(
            self.out_quads_buf.expect("out_quads"),
            0,
            (self.uploaded_node_count as u64) * QUAD_STRIDE,
        )?;
        let vis_flags: Vec<u32> = vis_raw
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect();
        let visible_count = vis_flags.iter().filter(|&&v| v != 0).count();
        Ok(CanvasGpuCullReadback {
            vis_flags,
            quad_bytes,
            visible_count,
        })
    }

    fn ensure_render_pipelines(
        &mut self,
        format: TextureFormat,
    ) -> (RenderPipelineId, RenderPipelineId) {
        let vp_bgl = self.vp_bgl;
        let dev = &self.device;
        let quad_pipe = *self.quad_pipelines.entry(format).or_insert_with(|| {
            create_quad_pipeline_with_depth(dev, vp_bgl, format, QuadKind::Basic, None)
        });
        let clear_pipe = *self
            .clear_pipelines
            .entry(format)
            .or_insert_with(|| create_clear_pipeline(dev, vp_bgl, format));
        (quad_pipe, clear_pipe)
    }

    fn validate_target_and_scissor(
        &self,
        target_view: TextureViewId,
        target_format: TextureFormat,
        camera: &InfiniteCanvasCamera,
        scissor: Option<RectU32>,
    ) -> Result<RectU32, GpuError> {
        let _ = camera.validate()?;
        let Some((fmt, tw, th)) = self.device.texture_view_info(target_view) else {
            return Err(GpuError::InvalidDescriptor {
                message: format!("unknown target texture view {}", target_view.raw()),
            });
        };
        if fmt != target_format
            || tw != camera.viewport_phys_width
            || th != camera.viewport_phys_height
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "target view ({fmt:?}, {tw}x{th}) mismatches camera ({target_format:?}, {}x{})",
                    camera.viewport_phys_width, camera.viewport_phys_height
                ),
            });
        }
        let full = RectU32::new(0, 0, tw, th);
        if let Some(r) = scissor {
            if r.x.checked_add(r.width).is_none_or(|e| e > tw)
                || r.y.checked_add(r.height).is_none_or(|e| e > th)
            {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("scissor rect {r:?} exceeds target {tw}x{th}"),
                });
            }
            return Ok(r);
        }
        Ok(full)
    }

    /// 单命令缓冲零 CPU 回读 GPU-Driven 无限画布渲染（计算剔除 -> 显式状态屏障 -> Tier-0 直接实例化绘制）。
    ///
    /// 当 `scissor` 为 `Some(rect)` 时采用 `LoadOp::Load` + `sdf_clear` 仅刷新 `rect` 区域像素，
    /// 区域外像素严格原样保留，与整帧渲染保持 0-LSB 比特一致。
    pub fn render_gpu_driven(
        &mut self,
        target_view: TextureViewId,
        target_format: TextureFormat,
        camera: &InfiniteCanvasCamera,
        clear_rgba: [u8; 4],
        scissor: Option<RectU32>,
    ) -> Result<CanvasGpuRenderStats, GpuError> {
        let active_scissor =
            self.validate_target_and_scissor(target_view, target_format, camera, scissor)?;
        if active_scissor.is_empty() {
            return Ok(CanvasGpuRenderStats {
                total_nodes: self.uploaded_node_count,
                workgroups_dispatched: 0,
                partial_scissor: scissor.is_some(),
            });
        }

        let (quad_pipe, clear_pipe) = self.ensure_render_pipelines(target_format);
        let tw = camera.viewport_phys_width;
        let th = camera.viewport_phys_height;
        let vp_bytes =
            pack_viewport_uniform_full(tw, th, clear_rgba, [0.0, 0.0], 0, None, target_format);
        self.device
            .write_buffer(self.vp_uniform_buf, 0, &vp_bytes)?;

        let count_u32 = self.uploaded_node_count as u32;
        let workgroups = if count_u32 > 0 {
            let ubo =
                camera.pack_cull_uniform(count_u32, target_format == TextureFormat::Rgba16Float);
            self.device.write_buffer(self.cull_uniform_buf, 0, &ubo)?;
            count_u32.div_ceil(CULL_WORKGROUP_SIZE)
        } else {
            0
        };

        let clear_color = premul_clear_color_for_format(clear_rgba, target_format);
        let mut rec = self
            .device
            .create_command_recorder(Some("zenui infinite canvas gpu-driven"));

        if count_u32 > 0 {
            let cull_bg = self.cull_bg.expect("cull bg");
            let out_quads_buf = self.out_quads_buf.expect("out quads");
            rec.begin_compute_pass(&ComputePassDescriptor {
                label: Some("zenui canvas cs_cull"),
            });
            rec.set_compute_pipeline(self.cull_pipeline);
            rec.set_bind_slots(0, cull_bg, &[]);
            rec.dispatch(workgroups, 1, 1);
            rec.end_compute_pass();
            rec.resource_barrier(&[ResourceBarrier {
                resource: BarrierResource::Buffer(out_quads_buf),
                before: ResourceState::UnorderedAccess,
                after: ResourceState::VertexOrConstantBuffer,
            }]);
        }

        let load_op = if scissor.is_some() {
            LoadOp::Load
        } else {
            LoadOp::Clear(clear_color)
        };
        rec.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui canvas sdf render"),
            color_attachments: &[ColorAttachment {
                view: target_view,
                load_op,
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        });
        rec.set_viewport(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: tw as f32,
            height: th as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        });
        rec.set_scissor_rect(active_scissor);
        if scissor.is_some() {
            rec.set_pipeline(clear_pipe);
            rec.set_bind_slots(0, self.vp_bg, &[0]);
            rec.draw(0..3, 0..1);
        }
        if count_u32 > 0 {
            rec.set_pipeline(quad_pipe);
            rec.set_bind_slots(0, self.vp_bg, &[0]);
            rec.set_vertex_buffer(0, self.out_quads_buf.expect("out quads"), 0, None);
            rec.draw(0..4, 0..count_u32);
        }
        rec.end_render_pass();
        self.device.submit(self.device.finish_recorder(rec))?;

        Ok(CanvasGpuRenderStats {
            total_nodes: self.uploaded_node_count,
            workgroups_dispatched: workgroups,
            partial_scissor: scissor.is_some(),
        })
    }

    /// 基于 CPU 语义 Oracle 剔除结果直接送入 Tier-0 `sdf_quad` 绘制（用于同后端 0-LSB 像素对拍验收）。
    pub fn render_from_cpu_oracle(
        &mut self,
        target_view: TextureViewId,
        target_format: TextureFormat,
        camera: &InfiniteCanvasCamera,
        clear_rgba: [u8; 4],
        scene: &InfiniteCanvasScene,
        scissor: Option<RectU32>,
    ) -> Result<usize, GpuError> {
        let active_scissor =
            self.validate_target_and_scissor(target_view, target_format, camera, scissor)?;
        if active_scissor.is_empty() {
            return Ok(0);
        }
        let oracle = scene.cull_oracle_cpu(camera, target_format == TextureFormat::Rgba16Float)?;
        let vis_count = oracle.visible_indices.len();
        let (quad_pipe, clear_pipe) = self.ensure_render_pipelines(target_format);

        let tw = camera.viewport_phys_width;
        let th = camera.viewport_phys_height;
        let vp_bytes =
            pack_viewport_uniform_full(tw, th, clear_rgba, [0.0, 0.0], 0, None, target_format);
        self.device
            .write_buffer(self.vp_uniform_buf, 0, &vp_bytes)?;

        if vis_count > 0 {
            let needed = oracle.compact_quad_bytes.len() as u64;
            if needed > self.direct_quads_cap || self.direct_quads_buf.is_none() {
                if let Some(old) = self.direct_quads_buf.take() {
                    self.device.destroy_buffer(old);
                }
                let new_cap = needed.next_power_of_two().max(QUAD_STRIDE * 16);
                let buf = self.device.create_buffer(&BufferDescriptor {
                    label: Some("zenui canvas cpu oracle quads"),
                    size: new_cap,
                    usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                })?;
                self.direct_quads_buf = Some(buf);
                self.direct_quads_cap = new_cap;
            }
            self.device.write_buffer(
                self.direct_quads_buf.expect("direct buf"),
                0,
                &oracle.compact_quad_bytes,
            )?;
        }

        let clear_color = premul_clear_color_for_format(clear_rgba, target_format);
        let load_op = if scissor.is_some() {
            LoadOp::Load
        } else {
            LoadOp::Clear(clear_color)
        };
        let mut rec = self
            .device
            .create_command_recorder(Some("zenui infinite canvas cpu oracle"));
        rec.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui canvas cpu oracle render"),
            color_attachments: &[ColorAttachment {
                view: target_view,
                load_op,
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        });
        rec.set_viewport(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: tw as f32,
            height: th as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        });
        rec.set_scissor_rect(active_scissor);
        if scissor.is_some() {
            rec.set_pipeline(clear_pipe);
            rec.set_bind_slots(0, self.vp_bg, &[0]);
            rec.draw(0..3, 0..1);
        }
        if vis_count > 0 {
            rec.set_pipeline(quad_pipe);
            rec.set_bind_slots(0, self.vp_bg, &[0]);
            rec.set_vertex_buffer(0, self.direct_quads_buf.expect("direct buf"), 0, None);
            rec.draw(0..4, 0..vis_count as u32);
        }
        rec.end_render_pass();
        self.device.submit(self.device.finish_recorder(rec))?;
        Ok(vis_count)
    }
}

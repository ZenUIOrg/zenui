//! 双轨宽色域/HDR/EDR/PQ 输出 Pass 管线（`#![forbid(unsafe_code)]`）。
//!
//! 负责将内部扩展线性 `Rgba16Float` `PersistentTarget`（`1.0 = SDR white`）按目标
//! [`OutputColorTransformMode`] 精确传输至交换链后备缓冲（`Rgba16Float` / `Rgb10a2Unorm` / `Bgra8Unorm`）：
//! - 全帧与局部 `R_cur` 脏矩形统一走单个 `RenderPass`；
//! - 局部 `R_cur` 强制 `LoadOp::Load` + 逐块剪裁矩形，严格保证 `R_cur` 之外零像素被触碰；
//! - 全部 Uniform 在 `begin_render_pass` 之前一次性定容上传，录制期间零缓冲重分配。

use std::collections::HashMap;

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferId, BufferUsages, ColorAttachment,
    ColorTargetState, ColorWrites, CommandRecorder, LoadOp, OutputColorTransformMode,
    PrimitiveTopology, RectU32, RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor,
    RenderPipelineId, ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, SurfaceConfig, TargetOpacityClass,
    TextureFormat, TextureViewId, ViewportRect,
};

use super::PlatformDevice;
use super::aot_shaders;

/// 单个输出 Pass 区域对应的 GPU Uniform（48 字节，16 字节对齐）。
#[derive(Clone, Copy, Debug)]
struct OutputPassUniform {
    dst_rect: [f32; 4],
    dst_inv_size: [f32; 4],
    mode_params: [f32; 4],
}

impl OutputPassUniform {
    const BYTE_SIZE: u32 = 48;

    fn write_le_bytes(self, dst: &mut [u8]) {
        let mut cursor = 0usize;
        for v in [self.dst_rect, self.dst_inv_size, self.mode_params] {
            for f in v {
                dst[cursor..cursor + 4].copy_from_slice(&f.to_le_bytes());
                cursor += 4;
            }
        }
    }
}

/// 传递给输出 Pass 的色彩空间与显示亮度参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputPassParams {
    /// 目标输出变换模式。
    pub mode: OutputColorTransformMode,
    /// Windows SDR 白点亮度（nits，默认 `80.0`）。
    pub sdr_white_level_nits: f32,
    /// macOS `LinearEdr` 为当前屏幕 `edr_headroom`（`>= 1.0`）；`PqBt2020` 为显示峰值亮度（nits，默认 `10000.0`）。
    pub max_nits_or_edr_headroom: f32,
}

impl OutputPassParams {
    /// 从 [`SurfaceConfig`] 派生精确的输出 Pass 参数。
    #[must_use]
    pub fn from_surface_config(config: &SurfaceConfig) -> Self {
        let mode = config.output_transform_mode();
        let max_nits_or_edr_headroom = match mode {
            OutputColorTransformMode::MacOsLinearEdr => config.edr_headroom.max(1.0),
            OutputColorTransformMode::WindowsPqBt2020 => 10_000.0,
            _ => 1.0,
        };
        Self {
            mode,
            sdr_white_level_nits: if config.sdr_white_level_nits.is_finite()
                && config.sdr_white_level_nits > 0.0
            {
                config.sdr_white_level_nits
            } else {
                80.0
            },
            max_nits_or_edr_headroom,
        }
    }

    const fn mode_code(self) -> f32 {
        match self.mode {
            OutputColorTransformMode::Identity => 0.0,
            OutputColorTransformMode::WindowsHdrScRgb => 1.0,
            OutputColorTransformMode::MacOsLinearEdr => 2.0,
            OutputColorTransformMode::WindowsPqBt2020 => 3.0,
            OutputColorTransformMode::SrgbFallback => 4.0,
        }
    }
}

/// 惰性初始化的双轨输出 Pass 管线池（按目标交换链纹理格式缓存 PSO）。
pub(super) struct OutputPassPipeline {
    device: PlatformDevice,
    uniform_bgl: BindSlotLayoutId,
    tex_bgl: BindSlotLayoutId,
    uniform_buf: BufferId,
    uniform_bg: BindGroupId,
    uniform_capacity: u64,
    uniform_stride: u32,
    pipelines: HashMap<TextureFormat, RenderPipelineId>,
    /// 本帧临时纹理绑定组缓存（析构前统一释放）。
    ephemeral_bgs: Vec<BindGroupId>,
}

impl OutputPassPipeline {
    pub(super) fn new(device: &PlatformDevice) -> Self {
        let uniform_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui output pass uniform bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: true,
                        min_size: u64::from(OutputPassUniform::BYTE_SIZE),
                    },
                }],
            })
            .expect("output pass uniform bgl");
        let tex_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui output pass tex bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: false },
                }],
            })
            .expect("output pass tex bgl");

        let align = device
            .capabilities()
            .min_uniform_buffer_offset_alignment
            .max(16);
        let raw_size = OutputPassUniform::BYTE_SIZE;
        let uniform_stride = raw_size.next_multiple_of(align);
        let initial_slots = 32u64;
        let uniform_capacity = u64::from(uniform_stride) * initial_slots;
        let uniform_buf = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui output pass uniform buffer"),
                size: uniform_capacity,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("output pass uniform buffer");
        let uniform_bg = Self::create_uniform_bg(device, uniform_bgl, uniform_buf, uniform_stride);

        Self {
            device: device.clone(),
            uniform_bgl,
            tex_bgl,
            uniform_buf,
            uniform_bg,
            uniform_capacity,
            uniform_stride,
            pipelines: HashMap::new(),
            ephemeral_bgs: Vec::new(),
        }
    }

    fn create_uniform_bg(
        device: &PlatformDevice,
        bgl: BindSlotLayoutId,
        buffer: BufferId,
        stride: u32,
    ) -> BindGroupId {
        device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui output pass uniform bg"),
                layout: bgl,
                entries: &[BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer,
                        offset: 0,
                        size: Some(u64::from(stride)),
                    },
                }],
            })
            .expect("output pass uniform bg")
    }

    fn ensure_uniform_capacity(&mut self, slot_count: usize) {
        let needed = u64::from(self.uniform_stride).saturating_mul(slot_count.max(1) as u64);
        if needed <= self.uniform_capacity {
            return;
        }
        let next_cap = needed.next_power_of_two();
        self.device.destroy_bind_group(self.uniform_bg);
        self.device.destroy_buffer(self.uniform_buf);
        self.uniform_buf = self
            .device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui output pass uniform buffer"),
                size: next_cap,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("output pass uniform buffer grow");
        self.uniform_bg = Self::create_uniform_bg(
            &self.device,
            self.uniform_bgl,
            self.uniform_buf,
            self.uniform_stride,
        );
        self.uniform_capacity = next_cap;
    }

    fn ensure_pipeline(&mut self, dst_format: TextureFormat) -> RenderPipelineId {
        if let Some(&pipe) = self.pipelines.get(&dst_format) {
            return pipe;
        }
        let pipe = self
            .device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("zenui output pass pipeline"),
                bind_slot_layouts: &[self.uniform_bgl, self.tex_bgl],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: Some("zenui output pass shader"),
                    source: ShaderSourcePayload::Aot(
                        aot_shaders::OUTPUT_PASS
                            .payload_for_entries(Some("vs_main"), Some("fs_main")),
                    ),
                    vertex_entry: Some("vs_main"),
                    fragment_entry: Some("fs_main"),
                    compute_entry: None,
                    sha256: Some(aot_shaders::OUTPUT_PASS.artifact_sha256),
                },
                vertex_buffers: &[],
                topology: PrimitiveTopology::TriangleStrip,
                color_targets: &[ColorTargetState {
                    format: dst_format,
                    blend: BlendMode::Replace,
                    write_mask: ColorWrites::ALL,
                }],
                depth_stencil: None,
            })
            .expect("output pass render pipeline");
        self.pipelines.insert(dst_format, pipe);
        pipe
    }

    /// 释放上一帧遗留的临时源纹理绑定组（可在队列排空或下一帧开始前安全调用）。
    pub(super) fn clear_ephemeral_bgs(&mut self) {
        for bg in self.ephemeral_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
    }

    /// 将 `src_view` 按 `params` 转换并写入 `dst_view` 的指定物理区域切片 `regions`：
    /// - `regions` 为空时执行整帧覆盖 `[0, 0, dst_w, dst_h]`；
    /// - `regions` 非空时仅写入每块 `RectU32`（`LoadOp::Load` + 逐块剪裁矩形），绝不触碰区域外像素。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        src_view: TextureViewId,
        dst_view: TextureViewId,
        dst_format: TextureFormat,
        dst_width: u32,
        dst_height: u32,
        params: OutputPassParams,
        regions: &[RectU32],
        is_opaque: bool,
    ) {
        if dst_width == 0 || dst_height == 0 {
            return;
        }
        let full_region = [RectU32::new(0, 0, dst_width, dst_height)];
        let effective_regions: &[RectU32] = if regions.is_empty() {
            &full_region
        } else {
            regions
        };

        // 预先过滤并夹紧至目标尺寸，并在 `begin_render_pass` 之前一次性定容上传全部 Uniform。
        let mut clamped: Vec<RectU32> = Vec::with_capacity(effective_regions.len());
        for &r in effective_regions {
            if r.width == 0 || r.height == 0 || r.x >= dst_width || r.y >= dst_height {
                continue;
            }
            let w = r.width.min(dst_width - r.x);
            let h = r.height.min(dst_height - r.y);
            if w > 0 && h > 0 {
                clamped.push(RectU32::new(r.x, r.y, w, h));
            }
        }
        if clamped.is_empty() {
            return;
        }

        self.ensure_uniform_capacity(clamped.len());
        let stride = self.uniform_stride as usize;
        let mut staging = vec![0u8; stride * clamped.len()];
        let inv_w = 1.0 / (dst_width as f32);
        let inv_h = 1.0 / (dst_height as f32);
        let mode_params = [
            params.mode_code(),
            params.sdr_white_level_nits,
            params.max_nits_or_edr_headroom,
            0.0,
        ];
        for (i, &r) in clamped.iter().enumerate() {
            let u = OutputPassUniform {
                dst_rect: [
                    r.x as f32,
                    r.y as f32,
                    (r.x + r.width) as f32,
                    (r.y + r.height) as f32,
                ],
                dst_inv_size: [inv_w, inv_h, dst_width as f32, dst_height as f32],
                mode_params,
            };
            let base = i * stride;
            u.write_le_bytes(&mut staging[base..base + OutputPassUniform::BYTE_SIZE as usize]);
        }
        self.device
            .write_buffer(self.uniform_buf, 0, &staging)
            .expect("output pass uniform write");

        let pipe = self.ensure_pipeline(dst_format);
        let src_bg = self
            .device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui output pass src bg"),
                layout: self.tex_bgl,
                entries: &[BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(src_view),
                }],
            })
            .expect("output pass src bg");
        self.ephemeral_bgs.push(src_bg);

        let opacity_class = if is_opaque {
            TargetOpacityClass::OpaqueScanout
        } else {
            TargetOpacityClass::AlphaBearing
        };
        // 局部脏矩形与整帧写入统一使用 `LoadOp::Load`（整帧 quad 覆盖 100% 像素；局部脏矩形严格保全 `R_cur` 以外原像素）。
        let pass_desc = RenderPassDescriptor {
            label: Some("zenui hdr/fp16 output pass"),
            color_attachments: &[ColorAttachment {
                view: dst_view,
                load_op: LoadOp::Load,
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class,
        };
        recorder.begin_render_pass(&pass_desc);
        recorder.set_pipeline(pipe);
        recorder.set_viewport(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: dst_width as f32,
            height: dst_height as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        });
        recorder.set_bind_slots(1, src_bg, &[]);
        for (i, &r) in clamped.iter().enumerate() {
            let dyn_off = (i as u32) * self.uniform_stride;
            recorder.set_scissor_rect(r);
            recorder.set_bind_slots(0, self.uniform_bg, &[dyn_off]);
            recorder.draw(0..4, 0..1);
        }
        recorder.end_render_pass();
    }
}

impl Drop for OutputPassPipeline {
    fn drop(&mut self) {
        self.clear_ephemeral_bgs();
        for (_, pipe) in self.pipelines.drain() {
            self.device.destroy_render_pipeline(pipe);
        }
        self.device.destroy_bind_group(self.uniform_bg);
        self.device.destroy_buffer(self.uniform_buf);
        self.device.destroy_bind_slot_layout(self.tex_bgl);
        self.device.destroy_bind_slot_layout(self.uniform_bgl);
    }
}

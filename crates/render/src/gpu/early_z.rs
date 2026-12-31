//! Stage 4B-2：条件根级纯深度整数内切核 Early-Z 引擎（`#![forbid(unsafe_code)]`）。
//!
//! 严格落实 ADR-0097 与蓝图五条数学硬约束，保证相对关闭路径的严格 0-LSB 逐比特等价：
//! 1. 仅在全帧、根级、零回读特效（无 `backdrop-filter` / 无根混合 / 无离屏滤镜 / 无局部未建深剪裁）
//!    且纯 Tier-0 SDF 帧启用；
//! 2. 按从后到前（back-to-front）绘制序为合格不透明凸角纯色矩形遮挡体分配递增秩 `k ∈ [1, 65534]`，
//!    深度公式 `z(k) = (65535 - k) / 65535.0` 在 `D16_UNORM` 上严格单调无碰撞（超 65,534 自动禁用）；
//! 3. Pass 1 为零片元着色器、零 `discard` 的 `Depth16Unorm` 纯深度预通（`CompareFunction::Less`,
//!    `depth_write = true`，保全硬件 Hi-Z），仅写入 `padding_box ∩ clip_rect` 扣除四角 `rx × ry`
//!    并严格向内整数物理像素取整 `[ceil(x0), ceil(y0), floor(x1), floor(y1)]` 的实心内切核；
//! 4. Pass 2 以 `CompareFunction::LessEqual`（`depth_write = false`）按从后到前绘制全部图元：
//!    首个遮挡体之前测 `z(0) = 1.0`，遮挡体 `k` 及其后至遮挡体 `k+1` 之前的图元测 `z(k)`；
//! 5. 默认 [`EarlyZPolicy::Auto`] 在估测隐藏过绘面积不足视口 50% 或遮挡体不足 2 个时自动关闭，
//!    空闲 60 帧后自动回收 `Depth16Unorm` 纹理。

use std::collections::HashMap;

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BufferDescriptor, BufferId, BufferUsages, ClearColor, ColorAttachment,
    CommandRecorder, CompareFunction, DepthStencilAttachment, DepthStencilState, LoadOp,
    PrimitiveTopology, RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor,
    RenderPipelineId, ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, TargetOpacityClass,
    TextureDescriptor, TextureFormat, TextureId, TextureUsages, TextureViewDescriptor,
    TextureViewId, VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};

use super::PlatformDevice;
use super::aot_shaders;
use super::atlas_pool::AtlasPageKind;
use super::clip_mask::{VIEWPORT_UNIFORM_SIZE, pack_viewport_uniform_with_depth};
use super::sdf_atlas::SdfMaskAtlas;
use super::sdf_image::{
    create_image_pipeline_with_depth, create_lcd_text_pipeline_with_depth,
    create_sprite_pipeline_with_depth,
};
use super::sdf_pipeline::{
    QuadInstance, QuadKind, SPRITE_ATTRS, SPRITE_STRIDE, SdfBatchBuffers, SdfDrawRun, SdfPipelines,
    ShadowKind, create_layer_blit_pipeline_with_depth, create_quad_pipeline_with_depth,
    create_shadow_pipeline_with_depth,
};
use super::sdf_planner::intersect_rect4;
use super::sdf_quad_affine::create_affine_quad_pipeline_with_depth;
use super::slug_text::create_slug_text_pipeline_with_depth;

/// `D16_UNORM` 零碰撞最大遮挡体秩上限（`k ∈ [1, 65534]`；清屏 `1.0` 对应 `k = 0`）。
pub const MAX_EARLY_Z_OCCLUDERS: u16 = 65_534;

/// 默认自动策略启用条件：估测被前景不透明核遮挡的过绘面积占比下限。
const AUTO_MIN_OCCLUDED_AREA_RATIO: f64 = 0.50;

/// 连续未启用 Early-Z 达到此帧数后自动释放 `Depth16Unorm` 深度纹理，空闲零显存占用。
const DEPTH_IDLE_RECLAIM_FRAMES: u32 = 60;

const PREPASS_INST_STRIDE: u64 = 32;
const PREPASS_VP_UBO_SIZE: u64 = 16;

const PREPASS_ATTRS: [VertexAttribute; 2] = [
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
];

/// 条件根级 Early-Z 启用策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EarlyZPolicy {
    /// 默认自适应：仅在全帧无回读根级纯 Tier-0 帧且遮挡体 `∈ [2, 65534]`、估测被遮挡面积 `>= 50%` 视口时启用。
    #[default]
    Auto,
    /// 凡满足根级全帧零回读与 `1..=65534` 合法遮挡体时即启用（用于确定性 0-LSB 回归对比）。
    AlwaysWhenEligible,
    /// 强制关闭 Early-Z（用于 A/B 0-LSB 逐像素基线对比）。
    Disabled,
}

/// 最近一帧条件 Early-Z 决策与执行观测统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EarlyZStats {
    /// 本帧是否实际执行了 Pass 1 深度预通 + Pass 2 `LessEqual` 硬件深度测试。
    pub active: bool,
    /// 参与 Pass 1 深度写入的合格不透明遮挡体秩数 `k ∈ [0, 65534]`。
    pub occluders: u32,
    /// Pass 1 发射的整数向内取整内切矩形核实例数（每遮挡体 1–2 个）。
    pub prepass_rects: u32,
    /// Pass 2 深度秩分段数。
    pub pass2_steps: u32,
    /// 估测被前景核遮挡的早期图元像素面积（px²）。
    pub estimated_occluded_px: u64,
}

/// `D16_UNORM` 零碰撞单调深度映射：`z(k) = (65535 - k) / 65535.0`。
///
/// - `k = 0` 对应背景远平面 `1.0`（首个遮挡体之前绘制的图元）；
/// - `k ∈ [1, 65534]` 按从后到前绘制序递增，更靠前的遮挡体 `z(k)` 严格更小。
#[inline]
#[must_use]
pub fn early_z_depth_for_rank(rank: u16) -> f32 {
    f32::from(65535_u16.saturating_sub(rank)) / 65535.0_f32
}

/// 单个经严格向内整数像素取整的 100% 不透明深度预通矩形核。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct EarlyZPrepassRect {
    pub(super) rect: [f32; 4],
    pub(super) rank: u16,
    pub(super) depth_z: f32,
}

/// 一帧的完整条件 Early-Z 执行计划。
pub(super) struct EarlyZPlan {
    pub(super) prepass_rects: Vec<EarlyZPrepassRect>,
    pub(super) pass2_steps: Vec<(u16, SdfDrawRun)>,
    pub(super) max_rank: u16,
    pub(super) stats: EarlyZStats,
}

#[inline]
fn strictly_inward_int_rect(r: [f32; 4]) -> Option<[f32; 4]> {
    if !r.iter().all(|v| v.is_finite()) {
        return None;
    }
    let x0 = r[0].ceil();
    let y0 = r[1].ceil();
    let x1 = r[2].floor();
    let y1 = r[3].floor();
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
}

#[inline]
fn rect_area_f64(r: [f32; 4]) -> f64 {
    if !r.iter().all(|v| v.is_finite()) {
        return 0.0;
    }
    let w = f64::from(r[2] - r[0]).max(0.0);
    let h = f64::from(r[3] - r[1]).max(0.0);
    w * h
}

/// 从单个 `QuadInstance` 提取至多 2 条严格整数内切不透明核心矩形（水平核 + 垂直核）。
///
/// 显式守住全部 0-LSB 资格约束：无共享 `ClipChain`、纯色模式（排除渐变/虚线）、`bg.a >= 1.0`、
/// 四角全凸（`p == 0 || p >= 1.0`，排除凹角）、取 `padding_box ∩ clip_rect ∩ viewport` 后
/// 扣除四角最大 `rx × ry` 盒并向内整数像素取整 `[ceil(x0), ceil(y0), floor(x1), floor(y1)]`。
pub(super) fn extract_quad_integer_inscribed_cores(
    q: &QuadInstance,
    vp_rect: [f32; 4],
) -> ([Option<[f32; 4]>; 2], usize) {
    if q.shape_clip[1] > 0 {
        return ([None, None], 0);
    }
    let mode = q.extra[0];
    // 仅限纯色矩形（Mode 0.0 border-box / Mode 1.0 padding-box），排除 Mode 2 渐变与 Mode 3 虚线。
    if !mode.is_finite() || mode < -0.5 || mode > 1.5 {
        return ([None, None], 0);
    }
    if !q.bg_color.iter().all(|v| v.is_finite()) || q.bg_color[3] < 1.0 {
        return ([None, None], 0);
    }
    // 核实打包的四角幂次均非凹角（0.0 = 直角，>= 1.0 = 凸超椭圆/bevel/round/squircle）。
    let p_scale = 1.0_f32 / 4096.0_f32;
    let cp = [
        f32::from((q.shape_clip[2] >> 16) as u16) * p_scale,
        f32::from((q.shape_clip[2] & 0xffff) as u16) * p_scale,
        f32::from((q.shape_clip[3] >> 16) as u16) * p_scale,
        f32::from((q.shape_clip[3] & 0xffff) as u16) * p_scale,
    ];
    if cp.iter().any(|&p| p > 0.0 && p < 1.0 - 1e-4) {
        return ([None, None], 0);
    }
    if !(q.bounds.iter().all(|v| v.is_finite())
        && q.clip_rect.iter().all(|v| v.is_finite())
        && q.radii.iter().all(|v| v.is_finite() && *v >= 0.0)
        && q.radii_y.iter().all(|v| v.is_finite() && *v >= 0.0)
        && q.border_widths.iter().all(|v| v.is_finite() && *v >= 0.0))
    {
        return ([None, None], 0);
    }
    // 严格取 `padding_box`（无边框时即 `bounds`），确保每像素 `cov_inner == 1.0` 且 `out.a == 1.0`。
    let bw = q.border_widths; // [top, right, bottom, left]
    let pad_box = [
        q.bounds[0] + bw[3],
        q.bounds[1] + bw[0],
        q.bounds[2] - bw[1],
        q.bounds[3] - bw[2],
    ];
    if pad_box[2] <= pad_box[0] || pad_box[3] <= pad_box[1] {
        return ([None, None], 0);
    }
    let eff_clip = intersect_rect4(q.clip_rect, vp_rect);
    if eff_clip[2] <= eff_clip[0] || eff_clip[3] <= eff_clip[1] {
        return ([None, None], 0);
    }

    let left_r = q.radii[0].max(q.radii[3]);
    let right_r = q.radii[1].max(q.radii[2]);
    let top_r = q.radii_y[0].max(q.radii_y[1]);
    let bot_r = q.radii_y[3].max(q.radii_y[2]);

    let h_raw = intersect_rect4(
        [
            pad_box[0] + left_r,
            pad_box[1],
            pad_box[2] - right_r,
            pad_box[3],
        ],
        eff_clip,
    );
    let v_raw = intersect_rect4(
        [
            pad_box[0],
            pad_box[1] + top_r,
            pad_box[2],
            pad_box[3] - bot_r,
        ],
        eff_clip,
    );
    let h_int = strictly_inward_int_rect(h_raw);
    let v_int = strictly_inward_int_rect(v_raw);

    match (h_int, v_int) {
        (Some(h), Some(v)) if h == v => ([Some(h), None], 1),
        (Some(h), Some(v)) => ([Some(h), Some(v)], 2),
        (Some(h), None) => ([Some(h), None], 1),
        (None, Some(v)) => ([Some(v), None], 1),
        (None, None) => ([None, None], 0),
    }
}

/// 基于最终提交给 GPU 的 `SdfBatchBuffers` 规划条件 Early-Z。
///
/// 当策略禁用、遮挡体超 `65,534`、存在 `post_runs` 或 `Auto` 过绘面积未达阈值时返回 `None`。
pub(super) fn plan_early_z_for_batches(
    policy: EarlyZPolicy,
    batches: &SdfBatchBuffers,
    vp_size: (u32, u32),
) -> Option<EarlyZPlan> {
    if policy == EarlyZPolicy::Disabled
        || batches.pre_runs.is_empty()
        || batches.has_post()
        || vp_size.0 == 0
        || vp_size.1 == 0
    {
        return None;
    }
    let vp_rect = [0.0_f32, 0.0, vp_size.0 as f32, vp_size.1 as f32];
    let vp_area = f64::from(vp_size.0) * f64::from(vp_size.1);

    let mut prepass_rects: Vec<EarlyZPrepassRect> = Vec::new();
    let mut pass2_steps: Vec<(u16, SdfDrawRun)> = Vec::with_capacity(batches.pre_runs.len() + 8);
    let mut quad_step_bounds: Vec<(u16, [f32; 4])> = Vec::new();
    let mut current_rank = 0_u16;

    for run in &batches.pre_runs {
        match run {
            SdfDrawRun::Quads {
                kind: QuadKind::Basic,
                range,
            } if range.start < range.end => {
                let mut seg_start = range.start;
                for q_idx in range.clone() {
                    let q = &batches.quad_instances[q_idx as usize];
                    let (cores, count) = extract_quad_integer_inscribed_cores(q, vp_rect);
                    if count > 0 {
                        if q_idx > seg_start {
                            pass2_steps.push((
                                current_rank,
                                SdfDrawRun::Quads {
                                    kind: QuadKind::Basic,
                                    range: seg_start..q_idx,
                                },
                            ));
                        }
                        if current_rank >= MAX_EARLY_Z_OCCLUDERS {
                            return None;
                        }
                        current_rank += 1;
                        let depth_z = early_z_depth_for_rank(current_rank);
                        for rect in cores.into_iter().take(count).flatten() {
                            prepass_rects.push(EarlyZPrepassRect {
                                rect,
                                rank: current_rank,
                                depth_z,
                            });
                        }
                        seg_start = q_idx;
                    }
                    let q_vis = intersect_rect4(intersect_rect4(q.bounds, q.clip_rect), vp_rect);
                    if q_vis[2] > q_vis[0] && q_vis[3] > q_vis[1] {
                        quad_step_bounds.push((current_rank, q_vis));
                    }
                }
                if seg_start < range.end {
                    pass2_steps.push((
                        current_rank,
                        SdfDrawRun::Quads {
                            kind: QuadKind::Basic,
                            range: seg_start..range.end,
                        },
                    ));
                }
            }
            other => {
                pass2_steps.push((current_rank, other.clone()));
            }
        }
    }

    if current_rank == 0 || prepass_rects.is_empty() {
        return None;
    }

    // 估测被更前景不透明内切核遮挡的早期矩形总像素面积（单调下界，O(Q * R) 限 256 核快速采样）。
    let mut occluded_px = 0.0_f64;
    if current_rank >= 2 || quad_step_bounds.len() >= 2 {
        let sample_limit = prepass_rects.len().min(256);
        let sample_cores = &prepass_rects[prepass_rects.len() - sample_limit..];
        for &(rank, qb) in &quad_step_bounds {
            let mut max_hit = 0.0_f64;
            for core in sample_cores {
                if core.rank > rank {
                    let inter = intersect_rect4(qb, core.rect);
                    let area = rect_area_f64(inter);
                    if area > max_hit {
                        max_hit = area;
                    }
                }
            }
            occluded_px += max_hit;
        }
    }

    let eligible = match policy {
        EarlyZPolicy::Disabled => false,
        EarlyZPolicy::AlwaysWhenEligible => current_rank >= 1,
        EarlyZPolicy::Auto => {
            current_rank >= 2 && occluded_px >= vp_area * AUTO_MIN_OCCLUDED_AREA_RATIO
        }
    };
    if !eligible {
        return None;
    }

    let stats = EarlyZStats {
        active: true,
        occluders: u32::from(current_rank),
        prepass_rects: prepass_rects.len() as u32,
        pass2_steps: pass2_steps.len() as u32,
        estimated_occluded_px: occluded_px.round() as u64,
    };
    Some(EarlyZPlan {
        prepass_rects,
        pass2_steps,
        max_rank: current_rank,
        stats,
    })
}

struct OwnedDepthTarget {
    texture: TextureId,
    view: TextureViewId,
    size: (u32, u32),
}

/// 挂在 [`super::GpuRenderer`] 内的条件 Early-Z 深度预通与 Pass 2 深度测试管线池。
///
/// 声明在 `sdf_pipelines` 之前：所有 Pass 2 子管线与绑定组在 `Drop` 或 `resize` 改格式时均先于
/// `SdfPipelines` 的父布局销毁，确保 `LiveResourceCounts::ZERO`。
pub(super) struct EarlyZPipeline {
    device: PlatformDevice,
    format: TextureFormat,
    prepass_vp_bgl: BindSlotLayoutId,
    prepass_vp_buf: BufferId,
    prepass_vp_bg: BindGroupId,
    prepass_pipeline: RenderPipelineId,
    prepass_inst_buf: Option<BufferId>,
    prepass_inst_cap: u64,
    last_prepass_size: (u32, u32),
    depth_target: Option<OwnedDepthTarget>,
    idle_frames: u32,
    // Pass 2 按深度秩动态偏移的 `ViewportUniform` 缓冲与绑定组（单调扩容、延迟退役）。
    vp_stride: u32,
    rank_vp_buf: Option<BufferId>,
    rank_vp_cap: u64,
    rank_vp_bg: Option<BindGroupId>,
    bound_clip_chain: Option<BufferId>,
    bound_mask_view: Option<TextureViewId>,
    retired_rank_bgs: Vec<BindGroupId>,
    retired_rank_bufs: Vec<BufferId>,
    // Pass 2 懒编译 `Depth16Unorm / LessEqual / depth_write = false` 管线集合。
    p2_quad_basic: Option<RenderPipelineId>,
    p2_quad_dashed: Option<RenderPipelineId>,
    p2_affine_quad: Option<RenderPipelineId>,
    p2_shadow_ring: Option<RenderPipelineId>,
    p2_shadow_blur: Option<RenderPipelineId>,
    p2_shadow_sharp: Option<RenderPipelineId>,
    p2_sprite: Option<RenderPipelineId>,
    p2_lcd_text: Option<RenderPipelineId>,
    p2_lcd_failed: bool,
    p2_image: Option<RenderPipelineId>,
    p2_slug: Option<RenderPipelineId>,
    p2_layer_blit: Option<RenderPipelineId>,
    prepass_staging: Vec<u8>,
    rank_vp_staging: Vec<u8>,
}

const PASS2_DEPTH_STATE: DepthStencilState = DepthStencilState {
    format: TextureFormat::Depth16Unorm,
    depth_write_enabled: false,
    depth_compare: CompareFunction::LessEqual,
};

impl EarlyZPipeline {
    pub(super) fn new(device: &PlatformDevice, format: TextureFormat) -> Self {
        let prepass_vp_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui early-z prepass vp bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: false,
                        min_size: PREPASS_VP_UBO_SIZE,
                    },
                }],
            })
            .expect("early-z prepass vp bgl");
        let prepass_vp_buf = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui early-z prepass vp ubo"),
                size: 256,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("early-z prepass vp ubo");
        let prepass_vp_bg = device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui early-z prepass vp bg"),
                layout: prepass_vp_bgl,
                entries: &[BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: prepass_vp_buf,
                        offset: 0,
                        size: Some(PREPASS_VP_UBO_SIZE),
                    },
                }],
            })
            .expect("early-z prepass vp bg");
        let prepass_pipeline = device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("zenui early-z depth-only prepass pipeline"),
                bind_slot_layouts: &[prepass_vp_bgl],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: Some("zenui early-z prepass shader"),
                    source: ShaderSourcePayload::Aot(aot_shaders::EARLY_Z_PREPASS.payload()),
                    vertex_entry: Some("vs_early_z"),
                    fragment_entry: None,
                    compute_entry: None,
                    sha256: Some(aot_shaders::EARLY_Z_PREPASS.artifact_sha256),
                },
                vertex_buffers: &[VertexBufferLayout {
                    array_stride: PREPASS_INST_STRIDE,
                    step_mode: VertexStepMode::Instance,
                    attributes: &PREPASS_ATTRS,
                }],
                topology: PrimitiveTopology::TriangleStrip,
                color_targets: &[],
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth16Unorm,
                    depth_write_enabled: true,
                    depth_compare: CompareFunction::Less,
                }),
            })
            .expect("early-z prepass pipeline");

        let align = device
            .capabilities()
            .min_uniform_buffer_offset_alignment
            .max(256);
        let vp_stride = (VIEWPORT_UNIFORM_SIZE as u32).next_multiple_of(align);

        Self {
            device: device.clone(),
            format,
            prepass_vp_bgl,
            prepass_vp_buf,
            prepass_vp_bg,
            prepass_pipeline,
            prepass_inst_buf: None,
            prepass_inst_cap: 0,
            last_prepass_size: (0, 0),
            depth_target: None,
            idle_frames: 0,
            vp_stride,
            rank_vp_buf: None,
            rank_vp_cap: 0,
            rank_vp_bg: None,
            bound_clip_chain: None,
            bound_mask_view: None,
            retired_rank_bgs: Vec::new(),
            retired_rank_bufs: Vec::new(),
            p2_quad_basic: None,
            p2_quad_dashed: None,
            p2_affine_quad: None,
            p2_shadow_ring: None,
            p2_shadow_blur: None,
            p2_shadow_sharp: None,
            p2_sprite: None,
            p2_lcd_text: None,
            p2_lcd_failed: false,
            p2_image: None,
            p2_slug: None,
            p2_layer_blit: None,
            prepass_staging: Vec::new(),
            rank_vp_staging: Vec::new(),
        }
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    /// 帧未使用 Early-Z 时计数并在空闲阈值后自动回收 `Depth16Unorm` 纹理。
    pub(super) fn note_idle_frame(&mut self) {
        self.idle_frames = self.idle_frames.saturating_add(1);
        if self.idle_frames >= DEPTH_IDLE_RECLAIM_FRAMES {
            self.release_depth_target();
        }
    }

    /// 命令提交完成后释放因扩容退役的临时缓冲与绑定组。
    pub(super) fn clear_ephemeral_bgs(&mut self) {
        for bg in self.retired_rank_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
        for buf in self.retired_rank_bufs.drain(..) {
            self.device.destroy_buffer(buf);
        }
    }

    fn release_depth_target(&mut self) {
        if let Some(dt) = self.depth_target.take() {
            self.device.destroy_texture_view(dt.view);
            self.device.destroy_texture(dt.texture);
        }
    }

    fn ensure_depth_target(&mut self, size: (u32, u32)) -> TextureViewId {
        let size = (size.0.max(1), size.1.max(1));
        if self.depth_target.as_ref().is_some_and(|dt| dt.size == size) {
            return self.depth_target.as_ref().expect("depth target").view;
        }
        self.release_depth_target();
        let texture = self
            .device
            .create_texture(&TextureDescriptor::d2(
                Some("zenui early-z depth16 target"),
                size.0,
                size.1,
                TextureFormat::Depth16Unorm,
                TextureUsages::RENDER_ATTACHMENT,
            ))
            .expect("early-z depth16 texture");
        let view = self
            .device
            .create_texture_view(texture, &TextureViewDescriptor::default())
            .expect("early-z depth16 view");
        self.depth_target = Some(OwnedDepthTarget {
            texture,
            view,
            size,
        });
        view
    }

    fn ensure_pass2_pipelines(
        &mut self,
        sdf: &mut SdfPipelines,
        steps: &[(u16, SdfDrawRun)],
    ) -> bool {
        let vp_bgl = sdf.viewport_bg_layout();
        let atlas_bgl = sdf.atlas_bgl();
        let slug_bgl = sdf.slug_bgl();
        let layer_bgl = sdf.layer_bgl();
        for (_, run) in steps {
            match run {
                SdfDrawRun::Quads { kind, range } if range.start < range.end => {
                    let slot = match kind {
                        QuadKind::Basic => &mut self.p2_quad_basic,
                        QuadKind::Dashed => &mut self.p2_quad_dashed,
                    };
                    if slot.is_none() {
                        *slot = Some(create_quad_pipeline_with_depth(
                            &self.device,
                            vp_bgl,
                            self.format,
                            *kind,
                            Some(PASS2_DEPTH_STATE),
                        ));
                    }
                }
                SdfDrawRun::AffineQuads(range)
                    if range.start < range.end && self.p2_affine_quad.is_none() =>
                {
                    self.p2_affine_quad = Some(create_affine_quad_pipeline_with_depth(
                        &self.device,
                        vp_bgl,
                        self.format,
                        Some(PASS2_DEPTH_STATE),
                    ));
                }
                SdfDrawRun::Shadows { kind, range } if range.start < range.end => {
                    let bgl = (*kind == ShadowKind::Blur && sdf.use_spandrel_lut())
                        .then(|| sdf.ensure_spandrel_lut())
                        .flatten();
                    let slot = match kind {
                        ShadowKind::Ring => &mut self.p2_shadow_ring,
                        ShadowKind::Blur => &mut self.p2_shadow_blur,
                        ShadowKind::SharpOffset => &mut self.p2_shadow_sharp,
                    };
                    if slot.is_none() {
                        *slot = Some(create_shadow_pipeline_with_depth(
                            &self.device,
                            vp_bgl,
                            bgl,
                            self.format,
                            *kind,
                            Some(PASS2_DEPTH_STATE),
                        ));
                    }
                }
                SdfDrawRun::Sprites {
                    page_kind, range, ..
                } if range.start < range.end => {
                    if *page_kind == AtlasPageKind::LcdRgba8 {
                        if self.p2_lcd_text.is_none() && !self.p2_lcd_failed {
                            match create_lcd_text_pipeline_with_depth(
                                &self.device,
                                vp_bgl,
                                atlas_bgl,
                                self.format,
                                &SPRITE_ATTRS,
                                SPRITE_STRIDE,
                                Some(PASS2_DEPTH_STATE),
                            ) {
                                Some(p) => self.p2_lcd_text = Some(p),
                                None => self.p2_lcd_failed = true,
                            }
                        }
                        if self.p2_lcd_text.is_none() {
                            return false;
                        }
                    } else if self.p2_sprite.is_none() {
                        self.p2_sprite = Some(create_sprite_pipeline_with_depth(
                            &self.device,
                            vp_bgl,
                            atlas_bgl,
                            self.format,
                            &SPRITE_ATTRS,
                            SPRITE_STRIDE,
                            Some(PASS2_DEPTH_STATE),
                        ));
                    }
                }
                SdfDrawRun::Images { range, .. }
                    if range.start < range.end && self.p2_image.is_none() =>
                {
                    self.p2_image = Some(create_image_pipeline_with_depth(
                        &self.device,
                        vp_bgl,
                        atlas_bgl,
                        self.format,
                        Some(PASS2_DEPTH_STATE),
                    ));
                }
                SdfDrawRun::SlugTexts(range)
                    if range.start < range.end && self.p2_slug.is_none() =>
                {
                    self.p2_slug = Some(create_slug_text_pipeline_with_depth(
                        &self.device,
                        vp_bgl,
                        slug_bgl,
                        self.format,
                        Some(PASS2_DEPTH_STATE),
                    ));
                }
                SdfDrawRun::LayerBlits(range)
                    if range.start < range.end && self.p2_layer_blit.is_none() =>
                {
                    self.p2_layer_blit = Some(create_layer_blit_pipeline_with_depth(
                        &self.device,
                        vp_bgl,
                        layer_bgl,
                        self.format,
                        Some(PASS2_DEPTH_STATE),
                    ));
                }
                _ => {}
            }
        }
        true
    }

    /// 预确保本帧 Pass 2 所需的全部深度测试管线就绪；若任一必备管线（如双源 LCD 深度管线）无法创建则返回 `false` 以无缝回退标准路径。
    pub(super) fn prepare_pass2_pipelines(
        &mut self,
        sdf: &mut SdfPipelines,
        plan: &EarlyZPlan,
    ) -> bool {
        self.ensure_pass2_pipelines(sdf, &plan.pass2_steps)
    }

    /// 执行 Pass 1（纯深度整数内切核预通）+ Pass 2（`LessEqual` 只读深度测试全量着色）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        sdf: &mut SdfPipelines,
        plan: &EarlyZPlan,
        target_view: TextureViewId,
        target_tex_size: (u32, u32),
        opacity_class: TargetOpacityClass,
        clear_rgba: [u8; 4],
        bg_clear: ClearColor,
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        slug_bg: Option<BindGroupId>,
        layer_bg: Option<BindGroupId>,
    ) {
        self.idle_frames = 0;
        let tw = target_tex_size.0.max(1);
        let th = target_tex_size.1.max(1);
        let depth_view = self.ensure_depth_target((tw, th));

        // 1. 更新 Pass 1 视口 UBO 与实例缓冲（零 `discard`，保全硬件 Hi-Z）。
        if self.last_prepass_size != (tw, th) {
            let scale_size = [2.0 / tw as f32, 2.0 / th as f32, tw as f32, th as f32];
            let mut bytes = [0_u8; 16];
            for (i, v) in scale_size.iter().enumerate() {
                bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
            }
            self.device
                .write_buffer(self.prepass_vp_buf, 0, &bytes)
                .expect("early-z prepass vp write");
            self.last_prepass_size = (tw, th);
        }

        self.prepass_staging.clear();
        self.prepass_staging
            .reserve(plan.prepass_rects.len() * (PREPASS_INST_STRIDE as usize));
        for item in &plan.prepass_rects {
            for f in item.rect {
                self.prepass_staging.extend_from_slice(&f.to_le_bytes());
            }
            for f in [item.depth_z, 0.0_f32, 0.0, 0.0] {
                self.prepass_staging.extend_from_slice(&f.to_le_bytes());
            }
        }
        let needed_inst = self.prepass_staging.len() as u64;
        if needed_inst > self.prepass_inst_cap || self.prepass_inst_buf.is_none() {
            let new_cap = needed_inst
                .next_power_of_two()
                .max(PREPASS_INST_STRIDE * 32);
            if let Some(old) = self.prepass_inst_buf.take() {
                self.retired_rank_bufs.push(old);
            }
            self.prepass_inst_buf = Some(
                self.device
                    .create_buffer(&BufferDescriptor {
                        label: Some("zenui early-z prepass instances"),
                        size: new_cap,
                        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                    })
                    .expect("early-z prepass inst buf"),
            );
            self.prepass_inst_cap = new_cap;
        }
        let prepass_buf = self.prepass_inst_buf.expect("prepass inst buf");
        self.device
            .write_buffer(prepass_buf, 0, &self.prepass_staging)
            .expect("early-z prepass inst write");

        // 2. 构建 Pass 2 按秩 `0..=max_rank` 排列的动态 `ViewportUniform` 表。
        let rank_slots = usize::from(plan.max_rank) + 1;
        let stride_usize = self.vp_stride as usize;
        let total_vp_bytes = rank_slots * stride_usize;
        self.rank_vp_staging.clear();
        self.rank_vp_staging.resize(total_vp_bytes, 0);
        for r in 0..=plan.max_rank {
            let depth_z = early_z_depth_for_rank(r);
            let vp = pack_viewport_uniform_with_depth(
                tw,
                th,
                clear_rgba,
                [0.0, 0.0],
                0,
                None,
                self.format,
                depth_z,
            );
            let base = usize::from(r) * stride_usize;
            self.rank_vp_staging[base..base + vp.len()].copy_from_slice(&vp);
        }
        let needed_vp = total_vp_bytes as u64;
        let mut need_rebuild_bg = self.rank_vp_bg.is_none()
            || self.bound_clip_chain != Some(sdf.clip_chain_buffer())
            || self.bound_mask_view != Some(sdf.dummy_clip_mask_view());
        if needed_vp > self.rank_vp_cap || self.rank_vp_buf.is_none() {
            let new_cap = needed_vp
                .next_power_of_two()
                .max(u64::from(self.vp_stride) * 16);
            if let Some(old) = self.rank_vp_buf.take() {
                self.retired_rank_bufs.push(old);
            }
            self.rank_vp_buf = Some(
                self.device
                    .create_buffer(&BufferDescriptor {
                        label: Some("zenui early-z pass2 rank vp ubo"),
                        size: new_cap,
                        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                    })
                    .expect("early-z rank vp buf"),
            );
            self.rank_vp_cap = new_cap;
            need_rebuild_bg = true;
        }
        let rank_vp_buf = self.rank_vp_buf.expect("rank vp buf");
        self.device
            .write_buffer(rank_vp_buf, 0, &self.rank_vp_staging)
            .expect("early-z rank vp write");
        if need_rebuild_bg {
            if let Some(old_bg) = self.rank_vp_bg.take() {
                self.retired_rank_bgs.push(old_bg);
            }
            let cc_buf = sdf.clip_chain_buffer();
            let mask_view = sdf.dummy_clip_mask_view();
            let bg = self
                .device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui early-z pass2 rank vp bg"),
                    layout: sdf.viewport_bg_layout(),
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::Buffer {
                                buffer: rank_vp_buf,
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
                                buffer: cc_buf,
                                offset: 0,
                                size: None,
                            },
                        },
                    ],
                })
                .expect("early-z rank vp bg");
            self.rank_vp_bg = Some(bg);
            self.bound_clip_chain = Some(cc_buf);
            self.bound_mask_view = Some(mask_view);
        }
        let rank_vp_bg = self.rank_vp_bg.expect("rank vp bg");

        let ready = self.ensure_pass2_pipelines(sdf, &plan.pass2_steps);
        debug_assert!(ready, "prepare_pass2_pipelines must succeed before encode");

        // 3. Pass 1：纯深度预通（清屏 1.0，CompareFunction::Less，写入各像素最前景遮挡体深度）。
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui early-z depth-only prepass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(DepthStencilAttachment {
                view: depth_view,
                depth_load_op: LoadOp::Clear(1.0),
                depth_store_op: StoreOp::Store,
            }),
            opacity_class,
        });
        recorder.set_pipeline(self.prepass_pipeline);
        recorder.set_bind_slots(0, self.prepass_vp_bg, &[]);
        recorder.set_vertex_buffer(0, prepass_buf, 0, None);
        recorder.draw(0..4, 0..(plan.prepass_rects.len() as u32));
        recorder.end_render_pass();

        // 4. Pass 2：单次着色通道，按深度秩绑定 `z(k)` 并执行 `CompareFunction::LessEqual` 硬件 Early-Z。
        let att = ColorAttachment {
            view: target_view,
            load_op: LoadOp::Clear(bg_clear),
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui early-z color pass"),
            color_attachments: &[att],
            depth_stencil_attachment: Some(DepthStencilAttachment {
                view: depth_view,
                depth_load_op: LoadOp::Load,
                depth_store_op: StoreOp::Discard,
            }),
            opacity_class,
        });

        let bufs = sdf.instance_buffers();
        let spandrel_bg = sdf.spandrel_lut_bg();
        let mut active_rank = u16::MAX;
        let mut active_pipe = 0_u8;
        let mut active_vb = 0_u8;
        let mut active_bg1: Option<BindGroupId> = None;

        for (rank, run) in &plan.pass2_steps {
            if *rank != active_rank {
                let offset = u32::from(*rank) * self.vp_stride;
                recorder.set_bind_slots(0, rank_vp_bg, &[offset]);
                active_rank = *rank;
            }
            match run {
                SdfDrawRun::Quads { kind, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let (pid, pipe) = match kind {
                        QuadKind::Basic => (1_u8, self.p2_quad_basic.expect("p2 quad basic")),
                        QuadKind::Dashed => (7_u8, self.p2_quad_dashed.expect("p2 quad dashed")),
                    };
                    if active_pipe != pid {
                        recorder.set_pipeline(pipe);
                        active_pipe = pid;
                    }
                    if active_vb != 1 {
                        recorder.set_vertex_buffer(0, bufs.quad.expect("quad buf"), 0, None);
                        active_vb = 1;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::AffineQuads(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    if active_pipe != 11 {
                        recorder.set_pipeline(self.p2_affine_quad.expect("p2 affine quad"));
                        active_pipe = 11;
                    }
                    if active_vb != 7 {
                        recorder.set_vertex_buffer(
                            0,
                            bufs.affine_quad.expect("affine quad buf"),
                            0,
                            None,
                        );
                        active_vb = 7;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::Shadows { kind, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let (pid, pipe) = match kind {
                        ShadowKind::Ring => (2_u8, self.p2_shadow_ring.expect("p2 shadow ring")),
                        ShadowKind::Blur => (3_u8, self.p2_shadow_blur.expect("p2 shadow blur")),
                        ShadowKind::SharpOffset => {
                            (4_u8, self.p2_shadow_sharp.expect("p2 shadow sharp"))
                        }
                    };
                    if active_pipe != pid {
                        recorder.set_pipeline(pipe);
                        active_pipe = pid;
                    }
                    if *kind == ShadowKind::Blur
                        && let Some(bg) = spandrel_bg
                        && active_bg1 != Some(bg)
                    {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 2 {
                        recorder.set_vertex_buffer(0, bufs.shadow.expect("shadow buf"), 0, None);
                        active_vb = 2;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::Sprites {
                    page_kind,
                    page,
                    range,
                } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(bg) = atlas.page_bind_group(*page_kind, *page) else {
                        continue;
                    };
                    let (pid, pipe) = if *page_kind == AtlasPageKind::LcdRgba8 {
                        let Some(p) = self.p2_lcd_text else {
                            continue;
                        };
                        (9_u8, p)
                    } else {
                        (5_u8, self.p2_sprite.expect("p2 sprite"))
                    };
                    if active_pipe != pid {
                        recorder.set_pipeline(pipe);
                        active_pipe = pid;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 3 {
                        recorder.set_vertex_buffer(0, bufs.sprite.expect("sprite buf"), 0, None);
                        active_vb = 3;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::Images { texture_id, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(&bg) = image_bgs.get(texture_id) else {
                        continue;
                    };
                    if active_pipe != 8 {
                        recorder.set_pipeline(self.p2_image.expect("p2 image"));
                        active_pipe = 8;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 5 {
                        recorder.set_vertex_buffer(0, bufs.image.expect("image buf"), 0, None);
                        active_vb = 5;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::SlugTexts(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(bg) = slug_bg else {
                        continue;
                    };
                    if active_pipe != 10 {
                        recorder.set_pipeline(self.p2_slug.expect("p2 slug"));
                        active_pipe = 10;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 6 {
                        recorder.set_vertex_buffer(0, bufs.slug.expect("slug buf"), 0, None);
                        active_vb = 6;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::LayerBlits(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(bg) = layer_bg else {
                        continue;
                    };
                    if active_pipe != 6 {
                        recorder.set_pipeline(self.p2_layer_blit.expect("p2 layer blit"));
                        active_pipe = 6;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 4 {
                        recorder.set_vertex_buffer(
                            0,
                            bufs.layer_blit.expect("layer blit buf"),
                            0,
                            None,
                        );
                        active_vb = 4;
                    }
                    recorder.draw(0..4, range.clone());
                }
            }
        }
        recorder.end_render_pass();
    }
}

impl Drop for EarlyZPipeline {
    fn drop(&mut self) {
        self.clear_ephemeral_bgs();
        for p in [
            self.p2_quad_basic,
            self.p2_quad_dashed,
            self.p2_affine_quad,
            self.p2_shadow_ring,
            self.p2_shadow_blur,
            self.p2_shadow_sharp,
            self.p2_sprite,
            self.p2_lcd_text,
            self.p2_image,
            self.p2_slug,
            self.p2_layer_blit,
        ]
        .into_iter()
        .flatten()
        {
            self.device.destroy_render_pipeline(p);
        }
        if let Some(bg) = self.rank_vp_bg.take() {
            self.device.destroy_bind_group(bg);
        }
        if let Some(buf) = self.rank_vp_buf.take() {
            self.device.destroy_buffer(buf);
        }
        self.release_depth_target();
        if let Some(buf) = self.prepass_inst_buf.take() {
            self.device.destroy_buffer(buf);
        }
        self.device.destroy_render_pipeline(self.prepass_pipeline);
        self.device.destroy_bind_group(self.prepass_vp_bg);
        self.device.destroy_buffer(self.prepass_vp_buf);
        self.device.destroy_bind_slot_layout(self.prepass_vp_bgl);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d16_unorm_depth_mapping_is_strictly_monotone_bijection_for_rtne_and_half_up() {
        let mut prev_rtne = u16::MAX;
        let mut prev_half_up = u16::MAX;
        for k in 0_u16..=65535_u16 {
            let z = early_z_depth_for_rank(k);
            assert!((0.0..=1.0).contains(&z), "out of range z={z} for k={k}");
            let scaled = z * 65535.0_f32;
            let q_rtne = scaled.round_ties_even() as u16;
            let q_half_up = (scaled + 0.5_f32).floor() as u16;
            let expected = 65535_u16 - k;
            assert_eq!(q_rtne, expected, "RTNE collision at k={k}");
            assert_eq!(q_half_up, expected, "round-half-up collision at k={k}");
            if k > 0 {
                assert!(q_rtne < prev_rtne, "non-monotone RTNE at k={k}");
                assert!(q_half_up < prev_half_up, "non-monotone half-up at k={k}");
            }
            prev_rtne = q_rtne;
            prev_half_up = q_half_up;
        }
    }

    #[test]
    fn strictly_inward_integer_core_excludes_partial_pixels_and_concave_corners() {
        let q = QuadInstance {
            bounds: [10.2, 20.4, 110.8, 120.6],
            clip_rect: [0.0, 0.0, 200.0, 200.0],
            radii: [8.5, 8.5, 8.5, 8.5],
            border_widths: [0.0; 4],
            bg_color: [1.0, 0.0, 0.0, 1.0],
            border_or_bg2: [0.0; 4],
            extra: [0.0; 4],
            radii_y: [8.5, 8.5, 8.5, 8.5],
            shape_clip: [0, 0, (8192 << 16) | 8192, (8192 << 16) | 8192],
        };
        let (cores, count) = extract_quad_integer_inscribed_cores(&q, [0.0, 0.0, 200.0, 200.0]);
        assert_eq!(count, 2);
        // Horizontal core: [ceil(10.2+8.5)=19, ceil(20.4)=21, floor(110.8-8.5)=102, floor(120.6)=120]
        assert_eq!(cores[0], Some([19.0, 21.0, 102.0, 120.0]));
        // Vertical core: [ceil(10.2)=11, ceil(20.4+8.5)=29, floor(110.8)=110, floor(120.6-8.5)=112]
        assert_eq!(cores[1], Some([11.0, 29.0, 110.0, 112.0]));

        // Sub-convex / concave encoded p (< 1.0) must be strictly rejected.
        let mut concave = q;
        concave.shape_clip[2] = (2048 << 16) | 2048; // p = 0.5
        let (_, concave_count) =
            extract_quad_integer_inscribed_cores(&concave, [0.0, 0.0, 200.0, 200.0]);
        assert_eq!(concave_count, 0);

        // Translucent or gradient or clip-chain quads must be rejected.
        let mut translucent = q;
        translucent.bg_color[3] = 0.99;
        assert_eq!(
            extract_quad_integer_inscribed_cores(&translucent, [0.0, 0.0, 200.0, 200.0]).1,
            0
        );
        let mut grad = q;
        grad.extra[0] = 2.0;
        assert_eq!(
            extract_quad_integer_inscribed_cores(&grad, [0.0, 0.0, 200.0, 200.0]).1,
            0
        );
        let mut chained = q;
        chained.shape_clip[1] = 1;
        assert_eq!(
            extract_quad_integer_inscribed_cores(&chained, [0.0, 0.0, 200.0, 200.0]).1,
            0
        );
    }

    #[test]
    fn early_z_disables_above_65534_occluders() {
        let mut batches = SdfBatchBuffers::default();
        let solid = QuadInstance {
            bounds: [0.0, 0.0, 100.0, 100.0],
            clip_rect: [0.0, 0.0, 100.0, 100.0],
            radii: [0.0; 4],
            border_widths: [0.0; 4],
            bg_color: [0.2, 0.4, 0.6, 1.0],
            border_or_bg2: [0.0; 4],
            extra: [0.0; 4],
            radii_y: [0.0; 4],
            shape_clip: [0; 4],
        };
        for _ in 0..=usize::from(MAX_EARLY_Z_OCCLUDERS) {
            batches.push_quad_to(super::super::sdf_pipeline::SdfPassTarget::Pre, solid);
        }
        assert!(
            plan_early_z_for_batches(EarlyZPolicy::AlwaysWhenEligible, &batches, (100, 100))
                .is_none(),
            "more than 65,534 occluders must automatically disable Early-Z"
        );
    }
}

//! 现代光学材质引擎：13-tap Jiménez/Karis 抗闪烁预滤 + `2^k` 内容空间相位锁定连续 Dual Kawase、
//! 多阶连续 Progressive Blur、Liquid Glass、Acrylic 与 Mica（`#![forbid(unsafe_code)]`）。
//!
//! 核心不变量（ADR-0097）：
//! - **首次降采样抗闪烁**：`1× -> 1/2×` 使用 13-tap Jiménez（HDR 可选 Karis 亮度加权），消除 1px 文字滚动闪烁；
//! - **`2^k` 内容空间相位锁定**：给定内容滚动原点 `(scroll_x, scroll_y)`，每层金字塔 `k` 的采样格点严格锁定在
//!   内容空间 `2^k` 整数倍处，跨帧滚动零亚纹素抖动且零空间相位偏移；
//! - **全材质 C⁰ 连续半径无跳变**：各层级重建视图 `recon(L)` 仅依赖整数层 `L` 与固定核偏移 `1.0`
//!   （`L=0 -> 原图`，`L=1 -> 13-tap 预滤 down[0]`，`L>=2 -> up_pool[L-2]` 对 `down[L-1]` 做 8-tap 帐篷升采样），
//!   安全保护带按 `5 * 2^max_level + max_refract_px` 完整覆盖 `recon(L)` 含双线性脚印在内的 `4.25 * 2^L` 上游感受野，
//!   杜绝因 `max_level` 跨层扩容引起的边界截断跳变；`ProgressiveBlur` 在单 `RenderPass` 内按互斥区间
//!   `[b, b+1)` 逐像素求值连续层级 `c(t) = mix(c_min, c_max, t)`，全区间无跳变；
//! - **Liquid Glass 安全保护带**：槽位外扩涵盖色散后的最大折射位移 `refract_px * (1 + dispersion)`，且全部采样严格
//!   夹紧于 `backdrop_rect` 内，杜绝图集相邻槽位渗色；
//! - **单次提交多材质安全**：动态 Uniform 采用单调递增游标 `uniform_cursor` 与溢出旧块延迟退役，允许在同一
//!   [`CommandRecorder`] 内连续录制任意数量光学材质面板而不覆写偏移 `0`。

use std::collections::HashMap;

use zenui_gpu::{
    AddressMode, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, BindingSlotKind, BlendMode, BufferDescriptor, BufferId, BufferUsages,
    ClearColor, ColorAttachment, ColorTargetState, ColorWrites, CommandRecorder, FilterMode,
    LoadOp, PrimitiveTopology, RectU32, RenderDevice, RenderPassDescriptor,
    RenderPipelineDescriptor, RenderPipelineId, SamplerDescriptor, SamplerId,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, StoreOp, TargetOpacityClass, TextureDescriptor, TextureFormat, TextureId,
    TextureUsages, TextureViewDescriptor, TextureViewId, ViewportRect,
};

use super::PlatformDevice;
use super::aot_shaders;

/// 连续 Dual Kawase 支持的最大金字塔深度（`2^6 = 64×` 降采样，覆盖超大环境模糊与 Mica）。
pub const MAX_KAWASE_LEVELS: u32 = 6;

/// 单次光学材质绘制描述。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OpticalMaterialSpec {
    /// 连续半径相位锁定 Dual Kawase 背景模糊（支持任意实数模糊半径，零层级跳变）。
    DualKawase {
        /// 目标物理模糊半径（像素，`>= 0.0`）。
        blur_radius: f32,
        /// 滚动内容空间原点 `(scroll_x, scroll_y)`（物理像素），用于 `2^k` 格点相位锁定。
        content_origin: (f32, f32),
        /// 是否在首次 13-tap 预滤启用 Karis HDR 抗火萤亮度加权。
        karis_hdr: bool,
        /// 容器圆角半径（物理像素）。
        corner_radius: f32,
    },
    /// 单 RenderPass 方向性多阶连续渐进模糊（复用同一 Dual Kawase 金字塔逐像素按 `c(t)` 连续插值）。
    ProgressiveBlur {
        /// 起点模糊半径（物理像素）。
        min_radius: f32,
        /// 终点模糊半径（物理像素）。
        max_radius: f32,
        /// 渐进斜坡起点（相对目标矩形左上角的物理像素坐标）。
        start: (f32, f32),
        /// 渐进斜坡终点（相对目标矩形左上角的物理像素坐标）。
        end: (f32, f32),
        /// 是否对过渡权重应用 Hermite `smoothstep`。
        smooth: bool,
        /// 内容滚动原点（物理像素）。
        content_origin: (f32, f32),
        /// 容器圆角半径（物理像素）。
        corner_radius: f32,
    },
    /// 液态玻璃材质：Dual Kawase 模糊背景 + 曲面斜边 Snell 折射 + 色散 + Fresnel 边缘高光 + 色调。
    LiquidGlass {
        /// 背景模糊半径（物理像素）。
        blur_radius: f32,
        /// 曲面斜边宽度（物理像素）。
        bezel_width: f32,
        /// 最大折射位移（物理像素，严格受安全保护带保护）。
        refract_px: f32,
        /// 斜边色散系数（`[0.0, 0.35]`）。
        dispersion: f32,
        /// Fresnel 边缘高光强度（`[0.0, 1.0]`）。
        specular: f32,
        /// 玻璃色调 `[r, g, b, tint_opacity]`（位于目标工作空间）。
        tint_rgba: [f32; 4],
        /// 容器圆角半径（物理像素）。
        corner_radius: f32,
        /// 内容滚动原点（物理像素）。
        content_origin: (f32, f32),
    },
    /// Acrylic 亚克力材质：相位锁定 Dual Kawase + 光度调和 + 色调层 + 时域稳定微噪点。
    Acrylic {
        /// 背景模糊半径（物理像素）。
        blur_radius: f32,
        /// 亚克力色调 `[r, g, b, tint_opacity]`（位于目标工作空间）。
        tint_rgba: [f32; 4],
        /// 光度调和强度（`[0.0, 1.0]`）。
        luminosity_opacity: f32,
        /// 时域稳定 IGN 微噪点幅度（`>= 0.0`，建议 `0.015..0.03`）。
        noise_strength: f32,
        /// 容器圆角半径（物理像素）。
        corner_radius: f32,
        /// 内容滚动原点（物理像素）。
        content_origin: (f32, f32),
    },
    /// Mica 云母材质：大半径环境漫反射 Dual Kawase + 低对比光度调和 + 主题色调。
    Mica {
        /// 环境模糊半径（物理像素，典型 `48.0..96.0`）。
        blur_radius: f32,
        /// 云母主题色调 `[r, g, b, tint_opacity]`（位于目标工作空间）。
        tint_rgba: [f32; 4],
        /// 光度调和强度（`[0.0, 1.0]`）。
        luminosity_opacity: f32,
        /// 容器圆角半径（物理像素）。
        corner_radius: f32,
        /// 内容滚动原点（物理像素）。
        content_origin: (f32, f32),
    },
}

/// 连续 Dual Kawase 半径到金字塔层级的无跳变映射结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KawaseLevelPlan {
    /// 需要构建的最高金字塔层级（`0` 表示不降采样直通，`1..=MAX_KAWASE_LEVELS`）。
    pub max_level: u32,
    /// 用于插值的低层级索引 `lo`（`0..=max_level`）。
    pub level_lo: u32,
    /// 用于插值的高层级索引 `hi`（`lo..=max_level`）。
    pub level_hi: u32,
    /// 在 `recon(level_lo)` 与 `recon(level_hi)` 之间的连续混合因子 `[0.0, 1.0]`。
    pub mix_alpha: f32,
}

/// 将连续模糊半径映射至 `[0.0, MAX_KAWASE_LEVELS]` 的对数连续层级标尺。
#[inline]
fn continuous_kawase_level(blur_radius: f32) -> f32 {
    if !blur_radius.is_finite() || blur_radius <= 0.01 {
        return 0.0;
    }
    (1.0 + 0.5 * blur_radius)
        .log2()
        .clamp(0.0, MAX_KAWASE_LEVELS as f32)
}

/// 将连续模糊半径平滑映射至 Dual Kawase 层级与混合权重（全边界 C⁰ 无离散跳变）。
#[must_use]
pub fn kawase_level_plan(blur_radius: f32) -> KawaseLevelPlan {
    let continuous_level = continuous_kawase_level(blur_radius);
    if continuous_level <= 1e-4 {
        return KawaseLevelPlan {
            max_level: 0,
            level_lo: 0,
            level_hi: 0,
            mix_alpha: 0.0,
        };
    }
    let lo = (continuous_level.floor() as u32).min(MAX_KAWASE_LEVELS);
    let hi = (lo + 1).min(MAX_KAWASE_LEVELS);
    let frac = (continuous_level - lo as f32).clamp(0.0, 1.0);
    if lo == hi || frac <= 1e-4 {
        KawaseLevelPlan {
            max_level: lo,
            level_lo: lo,
            level_hi: lo,
            mix_alpha: 0.0,
        }
    } else {
        KawaseLevelPlan {
            max_level: hi,
            level_lo: lo,
            level_hi: hi,
            mix_alpha: frac,
        }
    }
}

/// Liquid Glass 与 Dual Kawase 槽位安全保护带最小像素宽度：`5 * 2^max_level + max_refract_px`。
///
/// 完整覆盖 `recon(L)` 含双线性脚印在内的 `4.25 * 2^L` 上游卷积感受野（`0.25 * 2^L` 合成双线性 +
/// `2.5 * 2^L` 8-tap 升采样 + `1.5 * 2^L` 级联降采样）与最大折射位移，保证 `recon(L)` 在子矩形
/// 边界同样严格独立于 `max_level`，彻底消除跨层边界跳变。
#[must_use]
pub const fn optical_safe_gutter_px(max_level: u32, max_refract_px: u32) -> u32 {
    let clamped = if max_level > MAX_KAWASE_LEVELS {
        MAX_KAWASE_LEVELS
    } else {
        max_level
    };
    (5u32 << clamped).saturating_add(max_refract_px)
}

/// 单层内容空间 `2^k` 相位锁定网格参数（纯 CPU 数学可测）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaseLockedLevel {
    /// 层级 `k`（`0` 为原始背景层，步距 `1 << k`）。
    pub level: u32,
    /// 本层在内容空间 `2^k` 整数格点坐标下的起始格点索引 `(base_x, base_y)`。
    pub base_index: (i64, i64),
    /// 本层离屏纹理宽/高（物理像素，覆盖完整 ROI + 安全保护带）。
    pub width: u32,
    /// 本层离屏纹理高度（物理像素）。
    pub height: u32,
    /// `dst_rect` 左上角相对本层格点原点的相位余量 `(phase_x, phase_y)`（处于层 0 物理像素单位）：
    /// 合成时 `level_k_pos = (local_dst + phase) / 2^k` 严格还原无漂移视口坐标。
    pub phase_in_level0: (f32, f32),
}

/// 计算从 `k = 0..=max_level` 全部 `2^k` 内容空间相位锁定层级网格。
///
/// 数学不变量：当 `content_origin` 沿任意整数或小数滚动偏移变化时，每层 `k` 的物理采样格点在
/// 内容坐标系下严格保持 `m * 2^k` 不变（零亚纹素游泳/闪烁），且 `phase_in_level0` 精确补偿视口对齐。
#[must_use]
pub fn build_phase_locked_pyramid(
    dst_rect: RectU32,
    content_origin: (f32, f32),
    max_level: u32,
    max_refract_px: u32,
) -> Vec<PhaseLockedLevel> {
    let max_l = max_level.min(MAX_KAWASE_LEVELS);
    let gutter = optical_safe_gutter_px(max_l, max_refract_px);
    let mut levels = Vec::with_capacity((max_l as usize) + 1);

    let ox = if content_origin.0.is_finite() {
        f64::from(content_origin.0)
    } else {
        0.0
    };
    let oy = if content_origin.1.is_finite() {
        f64::from(content_origin.1)
    } else {
        0.0
    };
    let cx0 = f64::from(dst_rect.x) + ox;
    let cy0 = f64::from(dst_rect.y) + oy;
    let pad = f64::from(gutter);
    let cov_x0 = cx0 - pad;
    let cov_y0 = cy0 - pad;
    let cov_x1 = cx0 + f64::from(dst_rect.width) + pad;
    let cov_y1 = cy0 + f64::from(dst_rect.height) + pad;

    for k in 0..=max_l {
        let stride = (1u64 << k) as f64;
        let bx0 = (cov_x0 / stride).floor() as i64;
        let by0 = (cov_y0 / stride).floor() as i64;
        let bx1 = (cov_x1 / stride).ceil() as i64;
        let by1 = (cov_y1 / stride).ceil() as i64;
        let w = (bx1 - bx0).max(1) as u32;
        let h = (by1 - by0).max(1) as u32;
        let phase_x = (cx0 - (bx0 as f64) * stride) as f32;
        let phase_y = (cy0 - (by0 as f64) * stride) as f32;
        levels.push(PhaseLockedLevel {
            level: k,
            base_index: (bx0, by0),
            width: w,
            height: h,
            phase_in_level0: (phase_x, phase_y),
        });
    }
    levels
}

/// 光学材质 GPU Uniform（160 字节，严格匹配 `optical_material.wgsl::OpticalUniform`）。
#[derive(Clone, Copy, Debug)]
struct OpticalUniform {
    dst_rect: [f32; 4],
    dst_inv_size: [f32; 4],
    src_rect: [f32; 4],
    header_params: [f32; 4],
    aux_rect: [f32; 4],
    optical_params0: [f32; 4],
    optical_params1: [f32; 4],
    tint_rgba: [f32; 4],
    shape_params: [f32; 4],
    phase_params: [f32; 4],
}

impl OpticalUniform {
    const BYTE_SIZE: u32 = 160;

    fn write_le_bytes(self, dst: &mut [u8]) {
        let mut cursor = 0usize;
        for v in [
            self.dst_rect,
            self.dst_inv_size,
            self.src_rect,
            self.header_params,
            self.aux_rect,
            self.optical_params0,
            self.optical_params1,
            self.tint_rgba,
            self.shape_params,
            self.phase_params,
        ] {
            for f in v {
                dst[cursor..cursor + 4].copy_from_slice(&f.to_le_bytes());
                cursor += 4;
            }
        }
    }
}

struct PyramidTex {
    tex: TextureId,
    view: TextureViewId,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OpticalPassEntry {
    PrefilterDown,
    KawaseDown,
    KawaseUp,
    Composite,
}

fn sanitize_f32(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

fn sanitize_tint(tint: [f32; 4], is_float: bool) -> [f32; 4] {
    let lo_rgb = if is_float { -10.0 } else { 0.0 };
    let hi_rgb = if is_float { 100.0 } else { 1.0 };
    [
        sanitize_f32(tint[0], lo_rgb, hi_rgb, 0.0),
        sanitize_f32(tint[1], lo_rgb, hi_rgb, 0.0),
        sanitize_f32(tint[2], lo_rgb, hi_rgb, 0.0),
        sanitize_f32(tint[3], 0.0, 1.0, 0.0),
    ]
}

/// 惰性初始化的光学材质渲染引擎（支持 `Bgra8Unorm` 与 `Rgba16Float` 双轨）。
pub(super) struct OpticalMaterialEngine {
    device: PlatformDevice,
    format: TextureFormat,
    uniform_bgl: BindSlotLayoutId,
    tex_bgl: BindSlotLayoutId,
    lin_sampler: SamplerId,
    uniform_buf: BufferId,
    uniform_bg: BindGroupId,
    uniform_capacity: u64,
    uniform_stride: u32,
    /// 当前命令录制器内已消耗的动态 Uniform 槽位游标（允许同帧单提交连续录制多块光学材质）。
    uniform_cursor: usize,
    /// 帧内动态扩容时退役的旧 `(BufferId, BindGroupId)`，保活至 `clear_ephemeral_bgs()` / `Drop` 销毁。
    retired_uniform_chunks: Vec<(BufferId, BindGroupId)>,
    pipelines: HashMap<OpticalPassEntry, RenderPipelineId>,
    /// 每层级降采样纹理池（索引 `0` 对应 level 1，`MAX_KAWASE_LEVELS - 1` 对应 level 6）。
    down_pool: Vec<Option<PyramidTex>>,
    /// 升采样重建纹理池（索引 `L - 2` 对应 `recon(L)` 的 level `L - 1` 帐篷重建结果，确保 `lo`/`hi` 槽位互斥）。
    up_pool: Vec<Option<PyramidTex>>,
    /// 同帧单命令录制器扩容时延后销毁的旧金字塔纹理，待提交后在 `clear_ephemeral_bgs` 中统一释放。
    retired_pyramid_textures: Vec<PyramidTex>,
    ephemeral_bgs: Vec<BindGroupId>,
}

impl OpticalMaterialEngine {
    pub(super) fn new(device: &PlatformDevice, format: TextureFormat) -> Self {
        let uniform_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui optical material uniform bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                        kind: BindingSlotKind::UniformBuffer {
                            dynamic_offset: true,
                            min_size: u64::from(OpticalUniform::BYTE_SIZE),
                        },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Sampler,
                    },
                ],
            })
            .expect("optical uniform bgl");
        let tex_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui optical material tex bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: true },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: true },
                    },
                ],
            })
            .expect("optical tex bgl");
        let lin_sampler = device
            .create_sampler(&SamplerDescriptor {
                label: Some("zenui optical linear sampler"),
                address_mode_u: AddressMode::ClampToEdge,
                address_mode_v: AddressMode::ClampToEdge,
                address_mode_w: AddressMode::ClampToEdge,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: FilterMode::Nearest,
            })
            .expect("optical linear sampler");

        let align = device
            .capabilities()
            .min_uniform_buffer_offset_alignment
            .max(16);
        let raw_size = OpticalUniform::BYTE_SIZE;
        let uniform_stride = raw_size.next_multiple_of(align);
        let uniform_capacity = u64::from(uniform_stride) * 64;
        let uniform_buf = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui optical material uniform buffer"),
                size: uniform_capacity,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("optical uniform buffer");
        let uniform_bg = Self::create_uniform_bg(
            device,
            uniform_bgl,
            uniform_buf,
            uniform_stride,
            lin_sampler,
        );

        let n_levels = MAX_KAWASE_LEVELS as usize;
        let mut down_pool = Vec::with_capacity(n_levels);
        let mut up_pool = Vec::with_capacity(n_levels);
        for _ in 0..n_levels {
            down_pool.push(None);
            up_pool.push(None);
        }

        Self {
            device: device.clone(),
            format,
            uniform_bgl,
            tex_bgl,
            lin_sampler,
            uniform_buf,
            uniform_bg,
            uniform_capacity,
            uniform_stride,
            uniform_cursor: 0,
            retired_uniform_chunks: Vec::new(),
            pipelines: HashMap::new(),
            down_pool,
            up_pool,
            retired_pyramid_textures: Vec::new(),
            ephemeral_bgs: Vec::new(),
        }
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    fn create_uniform_bg(
        device: &PlatformDevice,
        bgl: BindSlotLayoutId,
        buffer: BufferId,
        stride: u32,
        sampler: SamplerId,
    ) -> BindGroupId {
        device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui optical uniform bg"),
                layout: bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer,
                            offset: 0,
                            size: Some(u64::from(stride)),
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::Sampler(sampler),
                    },
                ],
            })
            .expect("optical uniform bg")
    }

    /// 预留 `slots` 个连续动态 Uniform 槽位并返回本次写入的起始槽位下标；
    /// 容量不足时分配更大缓冲并将当前缓冲推入 `retired_uniform_chunks` 延迟回收，绝不破坏同帧先前录制。
    fn reserve_uniform_slots(&mut self, slots: usize) -> usize {
        let count = slots.max(1);
        let end_slot = self.uniform_cursor.saturating_add(count);
        let needed = u64::from(self.uniform_stride).saturating_mul(end_slot as u64);
        if needed <= self.uniform_capacity {
            let base = self.uniform_cursor;
            self.uniform_cursor = end_slot;
            return base;
        }
        let next_cap = u64::from(self.uniform_stride)
            .saturating_mul(count as u64)
            .max(self.uniform_capacity.saturating_mul(2))
            .next_power_of_two();
        let new_buf = self
            .device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui optical material uniform buffer"),
                size: next_cap,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("optical uniform buffer grow");
        let new_bg = Self::create_uniform_bg(
            &self.device,
            self.uniform_bgl,
            new_buf,
            self.uniform_stride,
            self.lin_sampler,
        );
        let old_buf = std::mem::replace(&mut self.uniform_buf, new_buf);
        let old_bg = std::mem::replace(&mut self.uniform_bg, new_bg);
        self.retired_uniform_chunks.push((old_buf, old_bg));
        self.uniform_capacity = next_cap;
        self.uniform_cursor = count;
        0
    }

    fn ensure_pipeline(&mut self, entry: OpticalPassEntry) -> RenderPipelineId {
        if let Some(&pipe) = self.pipelines.get(&entry) {
            return pipe;
        }
        let (fs_entry, blend) = match entry {
            OpticalPassEntry::PrefilterDown => ("fs_kawase_prefilter_down", BlendMode::Replace),
            OpticalPassEntry::KawaseDown => ("fs_kawase_down", BlendMode::Replace),
            OpticalPassEntry::KawaseUp => ("fs_kawase_up", BlendMode::Replace),
            OpticalPassEntry::Composite => {
                ("fs_optical_composite", BlendMode::PremultipliedSrcOver)
            }
        };
        let pipe = self
            .device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("zenui optical material pipeline"),
                bind_slot_layouts: &[self.uniform_bgl, self.tex_bgl],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: Some("zenui optical material shader"),
                    source: ShaderSourcePayload::Aot(
                        aot_shaders::OPTICAL_MATERIAL
                            .payload_for_entries(Some("vs_main"), Some(fs_entry)),
                    ),
                    vertex_entry: Some("vs_main"),
                    fragment_entry: Some(fs_entry),
                    compute_entry: None,
                    sha256: Some(aot_shaders::OPTICAL_MATERIAL.artifact_sha256),
                },
                vertex_buffers: &[],
                topology: PrimitiveTopology::TriangleStrip,
                color_targets: &[ColorTargetState {
                    format: self.format,
                    blend,
                    write_mask: ColorWrites::ALL,
                }],
                depth_stencil: None,
            })
            .expect("optical pipeline");
        self.pipelines.insert(entry, pipe);
        pipe
    }

    fn ensure_pool_tex(
        device: &PlatformDevice,
        format: TextureFormat,
        slot: &mut Option<PyramidTex>,
        retired: &mut Vec<PyramidTex>,
        min_w: u32,
        min_h: u32,
        label: &str,
    ) -> (TextureViewId, u32, u32) {
        let max_dim = device.capabilities().max_texture_dimension_2d.min(8192);
        let req_w = min_w.clamp(1, max_dim);
        let req_h = min_h.clamp(1, max_dim);
        let need_alloc = slot
            .as_ref()
            .is_none_or(|t| t.width < req_w || t.height < req_h);
        if need_alloc {
            if let Some(old) = slot.take() {
                retired.push(old);
            }
            let alloc_w = req_w.next_multiple_of(64).min(max_dim).max(req_w);
            let alloc_h = req_h.next_multiple_of(64).min(max_dim).max(req_h);
            let tex = device
                .create_texture(&TextureDescriptor::d2(
                    Some(label),
                    alloc_w,
                    alloc_h,
                    format,
                    TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                ))
                .expect("optical pyramid tex");
            let view = device
                .create_texture_view(tex, &TextureViewDescriptor::default())
                .expect("optical pyramid view");
            *slot = Some(PyramidTex {
                tex,
                view,
                width: alloc_w,
                height: alloc_h,
            });
        }
        let t = slot.as_ref().expect("allocated");
        (t.view, t.width, t.height)
    }

    pub(super) fn clear_ephemeral_bgs(&mut self) {
        for bg in self.ephemeral_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
        for (buf, bg) in self.retired_uniform_chunks.drain(..) {
            self.device.destroy_bind_group(bg);
            self.device.destroy_buffer(buf);
        }
        for old in self.retired_pyramid_textures.drain(..) {
            self.device.destroy_texture_view(old.view);
            self.device.destroy_texture(old.tex);
        }
        self.uniform_cursor = 0;
    }

    /// 将单个光学材质（Dual Kawase / Progressive Blur / Liquid Glass / Acrylic / Mica）
    /// 以单命令录制器方式从只读 `backdrop_view` 的合法槽位 `backdrop_rect`（与 `dst_view` 共享物理像素原点）
    /// 合成至 `dst_view` 的 `dst_rect` 区域。
    ///
    /// 约束：`backdrop_view` 与 `dst_view` 必须为不同纹理（相同时直接早退防止 RTV/SRV 读写冲突）；
    /// 所有采样坐标严格夹紧在 `backdrop_rect` 与安全保护带内，杜绝相邻图集槽位渗色。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        backdrop_view: TextureViewId,
        backdrop_size: (u32, u32),
        backdrop_rect: RectU32,
        dst_view: TextureViewId,
        dst_size: (u32, u32),
        dst_rect: RectU32,
        spec: OpticalMaterialSpec,
    ) {
        if backdrop_view == dst_view
            || dst_rect.width == 0
            || dst_rect.height == 0
            || backdrop_size.0 == 0
            || backdrop_size.1 == 0
            || dst_size.0 == 0
            || dst_size.1 == 0
        {
            return;
        }
        let bx0 = backdrop_rect.x.min(backdrop_size.0);
        let by0 = backdrop_rect.y.min(backdrop_size.1);
        let bw = backdrop_rect.width.min(backdrop_size.0 - bx0);
        let bh = backdrop_rect.height.min(backdrop_size.1 - by0);
        if bw == 0 || bh == 0 {
            return;
        }
        let clamped_backdrop = RectU32::new(bx0, by0, bw, bh);

        let dx0 = dst_rect.x.min(dst_size.0);
        let dy0 = dst_rect.y.min(dst_size.1);
        let dw = dst_rect.width.min(dst_size.0 - dx0);
        let dh = dst_rect.height.min(dst_size.1 - dy0);
        if dw == 0 || dh == 0 {
            return;
        }
        // 使用夹紧至目标尺寸的 `clamped_dst` 杜绝 `u32` 加法溢出与越界超大金字塔分配。
        let clamped_dst = RectU32::new(dx0, dy0, dw, dh);
        let is_float = self.format.is_float();

        let (raw_origin, max_refract_px, karis_hdr, max_level, up_needed, prog_bands) = match spec {
            OpticalMaterialSpec::DualKawase {
                blur_radius,
                content_origin,
                karis_hdr,
                ..
            } => {
                let p = kawase_level_plan(blur_radius);
                let mut ups = Vec::with_capacity(2);
                if p.level_lo >= 2 {
                    ups.push(p.level_lo);
                }
                if p.level_hi >= 2 && p.level_hi != p.level_lo {
                    ups.push(p.level_hi);
                }
                (content_origin, 0u32, karis_hdr, p.max_level, ups, None)
            }
            OpticalMaterialSpec::ProgressiveBlur {
                min_radius,
                max_radius,
                content_origin,
                ..
            } => {
                let c_min = continuous_kawase_level(min_radius);
                let c_max = continuous_kawase_level(max_radius);
                let c_lo = c_min.min(c_max);
                let c_hi = c_min.max(c_max);
                let max_l = if c_hi <= 1e-4 {
                    0
                } else {
                    (c_hi.ceil() as u32).clamp(1, MAX_KAWASE_LEVELS)
                };
                let b_first = if max_l == 0 {
                    0
                } else {
                    (c_lo.floor() as u32).min(MAX_KAWASE_LEVELS - 1)
                };
                let b_last = if max_l == 0 {
                    0
                } else if c_hi <= (b_first as f32) + 1e-4 {
                    b_first
                } else {
                    ((c_hi - 1e-4).floor().max(0.0) as u32)
                        .min(MAX_KAWASE_LEVELS - 1)
                        .max(b_first)
                };
                let mut ups = Vec::with_capacity(MAX_KAWASE_LEVELS as usize);
                if max_l >= 2 {
                    let start_u = b_first.max(2);
                    let end_u = (b_last + 1).min(max_l);
                    for lv in start_u..=end_u {
                        if lv >= 2 {
                            ups.push(lv);
                        }
                    }
                }
                (
                    content_origin,
                    0u32,
                    is_float,
                    max_l,
                    ups,
                    Some((c_min, c_max, b_first, b_last)),
                )
            }
            OpticalMaterialSpec::LiquidGlass {
                blur_radius,
                refract_px,
                dispersion,
                content_origin,
                ..
            } => {
                let p = kawase_level_plan(blur_radius);
                let r_eff = sanitize_f32(refract_px, 0.0, 64.0, 0.0);
                let d_eff = sanitize_f32(dispersion, 0.0, 0.35, 0.0);
                let r_cap = (r_eff * (1.0 + d_eff)).ceil() as u32;
                let mut ups = Vec::with_capacity(2);
                if p.level_lo >= 2 {
                    ups.push(p.level_lo);
                }
                if p.level_hi >= 2 && p.level_hi != p.level_lo {
                    ups.push(p.level_hi);
                }
                (content_origin, r_cap, is_float, p.max_level, ups, None)
            }
            OpticalMaterialSpec::Acrylic {
                blur_radius,
                content_origin,
                ..
            }
            | OpticalMaterialSpec::Mica {
                blur_radius,
                content_origin,
                ..
            } => {
                let p = kawase_level_plan(blur_radius);
                let mut ups = Vec::with_capacity(2);
                if p.level_lo >= 2 {
                    ups.push(p.level_lo);
                }
                if p.level_hi >= 2 && p.level_hi != p.level_lo {
                    ups.push(p.level_hi);
                }
                (content_origin, 0u32, is_float, p.max_level, ups, None)
            }
        };

        let content_origin = (
            if raw_origin.0.is_finite() {
                raw_origin.0
            } else {
                0.0
            },
            if raw_origin.1.is_finite() {
                raw_origin.1
            } else {
                0.0
            },
        );

        let pyramid =
            build_phase_locked_pyramid(clamped_dst, content_origin, max_level, max_refract_px);

        let mut down_views: Vec<(TextureViewId, u32, u32)> = Vec::with_capacity(max_level as usize);
        for k in 1..=max_level {
            let idx = (k - 1) as usize;
            let lv = pyramid[k as usize];
            let dv = Self::ensure_pool_tex(
                &self.device,
                self.format,
                &mut self.down_pool[idx],
                &mut self.retired_pyramid_textures,
                lv.width,
                lv.height,
                "zenui optical kawase down",
            );
            down_views.push(dv);
        }

        let mut up_views: HashMap<u32, (TextureViewId, u32, u32)> =
            HashMap::with_capacity(up_needed.len());
        for &lv_k in &up_needed {
            let dst_lv = pyramid[(lv_k - 1) as usize];
            let uv = Self::ensure_pool_tex(
                &self.device,
                self.format,
                &mut self.up_pool[(lv_k - 2) as usize],
                &mut self.retired_pyramid_textures,
                dst_lv.width,
                dst_lv.height,
                "zenui optical kawase up",
            );
            up_views.insert(lv_k, uv);
        }

        struct PyramidCall {
            entry: OpticalPassEntry,
            src0: TextureViewId,
            dst_view: TextureViewId,
            dst_size: (u32, u32),
            scissor: RectU32,
            uniform: OpticalUniform,
        }
        struct CompositeDraw {
            src0: TextureViewId,
            src1: TextureViewId,
            uniform: OpticalUniform,
        }

        let mut pyramid_calls: Vec<PyramidCall> =
            Vec::with_capacity((max_level as usize) + up_needed.len());
        let src0_rect = [
            clamped_backdrop.x as f32,
            clamped_backdrop.y as f32,
            (clamped_backdrop.x + clamped_backdrop.width) as f32,
            (clamped_backdrop.y + clamped_backdrop.height) as f32,
        ];
        let edge_clamp = 1.0_f32;
        let fixed_tap = 1.0_f32;

        // 1. 降采样金字塔（Level 0 -> 1 使用 13-tap Jiménez/Karis 预滤，Level k-1 -> k 使用 5-tap Kawase）。
        for k in 1..=max_level {
            let lv_dst = pyramid[k as usize];
            let (dst_v, dst_tw, dst_th) = down_views[(k - 1) as usize];
            let (src_v, src_rect, phase_x, phase_y) = if k == 1 {
                let px = (lv_dst.base_index.0 as f64 * 2.0
                    - f64::from(content_origin.0)
                    - f64::from(clamped_backdrop.x)) as f32;
                let py = (lv_dst.base_index.1 as f64 * 2.0
                    - f64::from(content_origin.1)
                    - f64::from(clamped_backdrop.y)) as f32;
                (backdrop_view, src0_rect, px, py)
            } else {
                let lv_prev = pyramid[(k - 1) as usize];
                let (pv, _, _) = down_views[(k - 2) as usize];
                let px = (2 * lv_dst.base_index.0 - lv_prev.base_index.0) as f32;
                let py = (2 * lv_dst.base_index.1 - lv_prev.base_index.1) as f32;
                (
                    pv,
                    [0.0, 0.0, lv_prev.width as f32, lv_prev.height as f32],
                    px,
                    py,
                )
            };
            let entry = if k == 1 {
                OpticalPassEntry::PrefilterDown
            } else {
                OpticalPassEntry::KawaseDown
            };
            let pass_w = lv_dst.width.min(dst_tw);
            let pass_h = lv_dst.height.min(dst_th);
            pyramid_calls.push(PyramidCall {
                entry,
                src0: src_v,
                dst_view: dst_v,
                dst_size: (dst_tw, dst_th),
                scissor: RectU32::new(0, 0, pass_w, pass_h),
                uniform: OpticalUniform {
                    dst_rect: [0.0, 0.0, pass_w as f32, pass_h as f32],
                    dst_inv_size: [
                        1.0 / dst_tw as f32,
                        1.0 / dst_th as f32,
                        dst_tw as f32,
                        dst_th as f32,
                    ],
                    src_rect,
                    header_params: [0.0; 4],
                    aux_rect: [2.0, 2.0, phase_x, phase_y],
                    optical_params0: [
                        fixed_tap,
                        fixed_tap,
                        edge_clamp,
                        if karis_hdr { 1.0 } else { 0.0 },
                    ],
                    optical_params1: [0.0; 4],
                    tint_rgba: [0.0; 4],
                    shape_params: [0.0; 4],
                    phase_params: [0.0; 4],
                },
            });
        }

        // 2. 为实际需要混合的每个 `L >= 2` 发射单遍 8-tap 帐篷升采样 `down[L] -> up_pool[L - 2]`。
        for &lv_k in &up_needed {
            let lv_src = pyramid[lv_k as usize];
            let lv_dst = pyramid[(lv_k - 1) as usize];
            let (src_v, _, _) = down_views[(lv_k - 1) as usize];
            let (dst_v, dst_tw, dst_th) = up_views[&lv_k];
            let px = (lv_dst.base_index.0 - 2 * lv_src.base_index.0) as f32 * 0.5;
            let py = (lv_dst.base_index.1 - 2 * lv_src.base_index.1) as f32 * 0.5;
            let pass_w = lv_dst.width.min(dst_tw);
            let pass_h = lv_dst.height.min(dst_th);
            pyramid_calls.push(PyramidCall {
                entry: OpticalPassEntry::KawaseUp,
                src0: src_v,
                dst_view: dst_v,
                dst_size: (dst_tw, dst_th),
                scissor: RectU32::new(0, 0, pass_w, pass_h),
                uniform: OpticalUniform {
                    dst_rect: [0.0, 0.0, pass_w as f32, pass_h as f32],
                    dst_inv_size: [
                        1.0 / dst_tw as f32,
                        1.0 / dst_th as f32,
                        dst_tw as f32,
                        dst_th as f32,
                    ],
                    src_rect: [0.0, 0.0, lv_src.width as f32, lv_src.height as f32],
                    header_params: [0.0; 4],
                    aux_rect: [0.5, 0.5, px, py],
                    optical_params0: [fixed_tap, fixed_tap, edge_clamp, 0.0],
                    optical_params1: [0.0; 4],
                    tint_rgba: [0.0; 4],
                    shape_params: [0.0; 4],
                    phase_params: [0.0; 4],
                },
            });
        }

        let resolve_recon = |level: u32| -> (TextureViewId, [f32; 4], f32, (f32, f32)) {
            if level == 0 {
                (
                    backdrop_view,
                    src0_rect,
                    1.0,
                    (
                        (clamped_dst.x as f64 - clamped_backdrop.x as f64) as f32,
                        (clamped_dst.y as f64 - clamped_backdrop.y as f64) as f32,
                    ),
                )
            } else if level == 1 {
                let lv = pyramid[1];
                let (dv, tw, th) = down_views[0];
                (
                    dv,
                    [0.0, 0.0, lv.width.min(tw) as f32, lv.height.min(th) as f32],
                    0.5,
                    lv.phase_in_level0,
                )
            } else {
                let lv_dst = pyramid[(level - 1) as usize];
                let (uv, tw, th) = up_views[&level];
                (
                    uv,
                    [
                        0.0,
                        0.0,
                        lv_dst.width.min(tw) as f32,
                        lv_dst.height.min(th) as f32,
                    ],
                    1.0 / ((1u32 << (level - 1)) as f32),
                    lv_dst.phase_in_level0,
                )
            }
        };

        let dst_rect_f = [
            clamped_dst.x as f32,
            clamped_dst.y as f32,
            (clamped_dst.x + clamped_dst.width) as f32,
            (clamped_dst.y + clamped_dst.height) as f32,
        ];
        let dst_inv_size_f = [
            1.0 / dst_size.0 as f32,
            1.0 / dst_size.1 as f32,
            dst_size.0 as f32,
            dst_size.1 as f32,
        ];

        // 3. 构造最终合成绘制列表（普通材质 1 次 draw；`ProgressiveBlur` 在单 RenderPass 内按互斥层级区间发出 1..=6 次 draw）。
        let mut composite_draws: Vec<CompositeDraw> = Vec::with_capacity(6);
        if let Some((c_min, c_max, b_first, b_last)) = prog_bands {
            let OpticalMaterialSpec::ProgressiveBlur {
                start,
                end,
                smooth,
                corner_radius,
                ..
            } = spec
            else {
                unreachable!("prog_bands only set for ProgressiveBlur");
            };
            let sx = sanitize_f32(start.0, -65536.0, 65536.0, 0.0);
            let sy = sanitize_f32(start.1, -65536.0, 65536.0, 0.0);
            let ex = sanitize_f32(end.0, -65536.0, 65536.0, sx);
            let ey = sanitize_f32(end.1, -65536.0, 65536.0, sy);
            let dx = ex - sx;
            let dy = ey - sy;
            let len2 = dx * dx + dy * dy;
            let (dir_x, dir_y) = if len2.is_finite() && len2 > 1e-4 {
                (dx / len2, dy / len2)
            } else {
                (0.0, 0.0)
            };
            let corner_r = sanitize_f32(corner_radius, 0.0, 4096.0, 0.0);
            let smooth_flag = if smooth { 1.0 } else { 0.0 };

            if max_level == 0 {
                let (v0, r0, s0, ph0) = resolve_recon(0);
                composite_draws.push(CompositeDraw {
                    src0: v0,
                    src1: v0,
                    uniform: OpticalUniform {
                        dst_rect: dst_rect_f,
                        dst_inv_size: dst_inv_size_f,
                        src_rect: r0,
                        header_params: [0.0, 0.0, -1.0, 100.0],
                        aux_rect: r0,
                        optical_params0: [1.0, 0.0, edge_clamp, 0.0],
                        optical_params1: [sx, sy, dir_x, dir_y],
                        tint_rgba: [0.0; 4],
                        shape_params: [corner_r, smooth_flag, s0, s0],
                        phase_params: [ph0.0, ph0.1, ph0.0, ph0.1],
                    },
                });
            } else {
                for b in b_first..=b_last {
                    let hi_lv = (b + 1).min(max_level);
                    let (v_lo, rect_lo, inv_s_lo, ph_lo) = resolve_recon(b);
                    let (v_hi, rect_hi, inv_s_hi, ph_hi) = resolve_recon(hi_lv);
                    let band_lo = if b == b_first { -1.0 } else { b as f32 };
                    let band_hi = if b == b_last { 100.0 } else { (b + 1) as f32 };
                    composite_draws.push(CompositeDraw {
                        src0: v_lo,
                        src1: v_hi,
                        uniform: OpticalUniform {
                            dst_rect: dst_rect_f,
                            dst_inv_size: dst_inv_size_f,
                            src_rect: rect_lo,
                            header_params: [c_min, c_max, band_lo, band_hi],
                            aux_rect: rect_hi,
                            optical_params0: [1.0, b as f32, edge_clamp, 0.0],
                            optical_params1: [sx, sy, dir_x, dir_y],
                            tint_rgba: [0.0; 4],
                            shape_params: [corner_r, smooth_flag, inv_s_lo, inv_s_hi],
                            phase_params: [ph_lo.0, ph_lo.1, ph_hi.0, ph_hi.1],
                        },
                    });
                }
            }
        } else {
            let (plan, mode_f, blend_or_cap, opt1, tint_rgba, corner_r) = match spec {
                OpticalMaterialSpec::DualKawase {
                    blur_radius,
                    corner_radius,
                    ..
                } => {
                    let p = kawase_level_plan(blur_radius);
                    (
                        p,
                        0.0_f32,
                        p.mix_alpha,
                        [0.0; 4],
                        [0.0; 4],
                        sanitize_f32(corner_radius, 0.0, 4096.0, 0.0),
                    )
                }
                OpticalMaterialSpec::LiquidGlass {
                    blur_radius,
                    bezel_width,
                    refract_px,
                    dispersion,
                    specular,
                    tint_rgba,
                    corner_radius,
                    ..
                } => {
                    let p = kawase_level_plan(blur_radius);
                    let r_eff = sanitize_f32(refract_px, 0.0, 64.0, 0.0);
                    (
                        p,
                        2.0,
                        r_eff,
                        [
                            sanitize_f32(bezel_width, 1.0, 512.0, 16.0),
                            r_eff,
                            sanitize_f32(dispersion, 0.0, 0.35, 0.0),
                            sanitize_f32(specular, 0.0, 1.0, 0.0),
                        ],
                        sanitize_tint(tint_rgba, is_float),
                        sanitize_f32(corner_radius, 0.0, 4096.0, 0.0),
                    )
                }
                OpticalMaterialSpec::Acrylic {
                    blur_radius,
                    tint_rgba,
                    luminosity_opacity,
                    noise_strength,
                    corner_radius,
                    ..
                } => {
                    let p = kawase_level_plan(blur_radius);
                    let cr = sanitize_f32(corner_radius, 0.0, 4096.0, 0.0);
                    (
                        p,
                        3.0,
                        0.0,
                        [
                            sanitize_f32(luminosity_opacity, 0.0, 1.0, 0.0),
                            sanitize_f32(noise_strength, 0.0, 0.25, 0.0),
                            cr,
                            0.0,
                        ],
                        sanitize_tint(tint_rgba, is_float),
                        cr,
                    )
                }
                OpticalMaterialSpec::Mica {
                    blur_radius,
                    tint_rgba,
                    luminosity_opacity,
                    corner_radius,
                    ..
                } => {
                    let p = kawase_level_plan(blur_radius);
                    let cr = sanitize_f32(corner_radius, 0.0, 4096.0, 0.0);
                    (
                        p,
                        4.0,
                        0.0,
                        [
                            sanitize_f32(luminosity_opacity, 0.0, 1.0, 0.0),
                            0.0,
                            cr,
                            0.0,
                        ],
                        sanitize_tint(tint_rgba, is_float),
                        cr,
                    )
                }
                OpticalMaterialSpec::ProgressiveBlur { .. } => unreachable!(),
            };
            let (v_lo, rect_lo, inv_s_lo, ph_lo) = resolve_recon(plan.level_lo);
            let (v_hi, rect_hi, inv_s_hi, ph_hi) = resolve_recon(plan.level_hi);
            composite_draws.push(CompositeDraw {
                src0: v_lo,
                src1: v_hi,
                uniform: OpticalUniform {
                    dst_rect: dst_rect_f,
                    dst_inv_size: dst_inv_size_f,
                    src_rect: rect_lo,
                    header_params: [0.0; 4],
                    aux_rect: rect_hi,
                    optical_params0: [mode_f, blend_or_cap, edge_clamp, plan.mix_alpha],
                    optical_params1: opt1,
                    tint_rgba,
                    shape_params: [corner_r, 0.0, inv_s_lo, inv_s_hi],
                    phase_params: [ph_lo.0, ph_lo.1, ph_hi.0, ph_hi.1],
                },
            });
        }

        // 4. 在单调游标处预留槽位并一次性上传本批次全部 Uniform（同帧多材质绝不覆写偏移 0）。
        let total_slots = pyramid_calls.len() + composite_draws.len();
        let base_slot = self.reserve_uniform_slots(total_slots);
        let stride = self.uniform_stride as usize;
        let mut staging = vec![0u8; stride * total_slots];
        for (i, call) in pyramid_calls.iter().enumerate() {
            let base = i * stride;
            call.uniform
                .write_le_bytes(&mut staging[base..base + OpticalUniform::BYTE_SIZE as usize]);
        }
        for (j, draw) in composite_draws.iter().enumerate() {
            let base = (pyramid_calls.len() + j) * stride;
            draw.uniform
                .write_le_bytes(&mut staging[base..base + OpticalUniform::BYTE_SIZE as usize]);
        }
        let upload_offset = (base_slot as u64) * u64::from(self.uniform_stride);
        self.device
            .write_buffer(self.uniform_buf, upload_offset, &staging)
            .expect("optical uniform write");

        // 5a. 录制全部降/升采样金字塔 Pass。
        for (i, call) in pyramid_calls.iter().enumerate() {
            let pipe = self.ensure_pipeline(call.entry);
            let tex_bg = self
                .device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui optical tex bg"),
                    layout: self.tex_bgl,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::TextureView(call.src0),
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::TextureView(call.src0),
                        },
                    ],
                })
                .expect("optical tex bg");
            self.ephemeral_bgs.push(tex_bg);

            let pass_desc = RenderPassDescriptor {
                label: Some("zenui optical pyramid pass"),
                color_attachments: &[ColorAttachment {
                    view: call.dst_view,
                    load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
                    store_op: StoreOp::Store,
                }],
                depth_stencil_attachment: None,
                opacity_class: TargetOpacityClass::AlphaBearing,
            };
            recorder.begin_render_pass(&pass_desc);
            recorder.set_pipeline(pipe);
            recorder.set_viewport(ViewportRect {
                x: 0.0,
                y: 0.0,
                width: call.dst_size.0 as f32,
                height: call.dst_size.1 as f32,
                min_depth: 0.0,
                max_depth: 1.0,
            });
            recorder.set_scissor_rect(call.scissor);
            let dyn_off = ((base_slot + i) as u32) * self.uniform_stride;
            recorder.set_bind_slots(0, self.uniform_bg, &[dyn_off]);
            recorder.set_bind_slots(1, tex_bg, &[]);
            recorder.draw(0..4, 0..1);
            recorder.end_render_pass();
        }

        // 5b. 单 `RenderPass` 录制全部最终合成绘制（含 `ProgressiveBlur` 多阶互斥带）。
        let comp_pipe = self.ensure_pipeline(OpticalPassEntry::Composite);
        let pass_desc = RenderPassDescriptor {
            label: Some("zenui optical composite pass"),
            color_attachments: &[ColorAttachment {
                view: dst_view,
                load_op: LoadOp::Load,
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        };
        recorder.begin_render_pass(&pass_desc);
        recorder.set_pipeline(comp_pipe);
        recorder.set_viewport(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: dst_size.0 as f32,
            height: dst_size.1 as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        });
        recorder.set_scissor_rect(clamped_dst);
        for (j, draw) in composite_draws.iter().enumerate() {
            let tex_bg = self
                .device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui optical composite tex bg"),
                    layout: self.tex_bgl,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::TextureView(draw.src0),
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::TextureView(draw.src1),
                        },
                    ],
                })
                .expect("optical composite tex bg");
            self.ephemeral_bgs.push(tex_bg);
            let dyn_off = ((base_slot + pyramid_calls.len() + j) as u32) * self.uniform_stride;
            recorder.set_bind_slots(0, self.uniform_bg, &[dyn_off]);
            recorder.set_bind_slots(1, tex_bg, &[]);
            recorder.draw(0..4, 0..1);
        }
        recorder.end_render_pass();
    }
}

impl Drop for OpticalMaterialEngine {
    fn drop(&mut self) {
        self.clear_ephemeral_bgs();
        for (_, pipe) in self.pipelines.drain() {
            self.device.destroy_render_pipeline(pipe);
        }
        for t in self
            .down_pool
            .drain(..)
            .chain(self.up_pool.drain(..))
            .flatten()
        {
            self.device.destroy_texture_view(t.view);
            self.device.destroy_texture(t.tex);
        }
        self.device.destroy_bind_group(self.uniform_bg);
        self.device.destroy_buffer(self.uniform_buf);
        self.device.destroy_sampler(self.lin_sampler);
        self.device.destroy_bind_slot_layout(self.tex_bgl);
        self.device.destroy_bind_slot_layout(self.uniform_bgl);
    }
}

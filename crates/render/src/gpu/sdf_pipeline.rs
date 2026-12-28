//! 原生 GPU 实例化 SDF 渲染管线（`#![forbid(unsafe_code)]`）。
//!
//! 按需懒编译九条独立极简实例化管线（零动态数组、零循环展开爆炸）：
//! - `quad_pipeline`：闭式四角独立圆角矩形、实线边框环与 2-stop sRGB 线性渐变；
//! - `quad_dashed_pipeline`：虚线边框特化管线（仅当帧内存在虚线边框时按需编译，零启动编译开销）；
//! - `shadow_ring_pipeline`：闭式单调包含锐利内外阴影（Tailwind `ring-*` / 同心 spread / 矩形平移）；
//! - `shadow_blur_pipeline`：Spandrel 卷积分解四角圆角模糊外/内阴影（`96×96×32 R16Float` 3D LUT + 八分象限交换 `GL10` 及自动纯 `GL10` 回退）；
//! - `shadow_sharp_offset_pipeline`：偏移圆角锐利外/内阴影（自适应轴无数组求积，仅极罕见场景按需编译）；
//! - `sprite_pipeline`：多页格式分离 `MaskR8` / `ColorRgba8` 字形与仿射旋转图标精灵管线（最近邻/双线性双采样）；
//! - `image_pipeline`：原生 2D 图像与外部 [`zenui_gpu::SurfaceLease`] 纹理管线（`object-fit` + 四角精确解析圆角裁剪）；
//! - `clear_pipeline`：全屏三角形无混合裁剪清屏管线，支撑零 `scratch` 纯 SDF 局部提交；
//! - `layer_blit_pipeline`：纯 SDF 隔离不透明度组离屏图层贴回管线。
//!
//! 所有实例顶点属性均通过 `to_le_bytes()` 显式打包，零 `unsafe`、零 `bytemuck`；
//! 单帧内 Pre-Vello、Post-Vello 与离屏不透明度阶段共享同一组可自动扩容的 GPU 实例缓冲，
//! 每帧最多一次 `queue.write_buffer` 上传，杜绝多阶段写入覆盖竞态。

use std::collections::HashMap;
use std::ops::Range;

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferId, BufferUsages, ClearColor,
    ColorAttachment, ColorTargetState, ColorWrites, CommandRecorder, LoadOp, PrimitiveTopology,
    RectU32, RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor, RenderPipelineId,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, StoreOp, TargetOpacityClass, TextureFormat, TextureViewId,
    VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};

use super::atlas_pool::AtlasPageKind;
use super::sdf_atlas::SdfMaskAtlas;
use super::sdf_image::{
    IMAGE_STRIDE, ImageInstance, create_image_pipeline, create_lcd_text_pipeline, pack_image,
};
use super::spandrel_lut::{SPANDREL_LUT_UV_DIM, SpandrelLutGpu};
use super::wgpu_backend::WgpuDevice;

const WGSL_SDF_QUAD: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_quad.wgsl")
);
const WGSL_SDF_QUAD_DASHED: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_quad_dashed.wgsl")
);
const WGSL_SDF_SHADOW_RING: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_shadow_ring.wgsl")
);
const WGSL_SDF_SHADOW_BLUR_LUT: &str = concat!(
    include_str!("sdf_common.wgsl"),
    r#"
@group(1) @binding(0)
var t_spandrel_lut: texture_3d<f32>;

@group(1) @binding(1)
var s_spandrel_lut: sampler;

fn spandrel_phi_eval(un: f32, vn: f32, rn: f32) -> f32 {
    if rn <= 0.0 || un <= -3.5 || un >= rn + 3.5 || vn <= -3.5 || vn >= rn + 3.5 {
        return 0.0;
    }
    if rn <= 4.0 {
        let inv_span = 1.0 / (rn + 7.0);
        let u_n = clamp((un + 3.5) * inv_span, 0.0, 1.0);
        let v_n = clamp((vn + 3.5) * inv_span, 0.0, 1.0);
        let r_n = clamp(rn * 0.25, 0.0, 1.0);
        // 半纹素中心重映射，防止端点切片边界发生 ~2.2 LSB 插值跳变。
        let uvw = vec3<f32>(
            (u_n * 95.0 + 0.5) / 96.0,
            (v_n * 95.0 + 0.5) / 96.0,
            (r_n * 31.0 + 0.5) / 32.0,
        );
        return textureSampleLevel(t_spandrel_lut, s_spandrel_lut, uvw, 0.0).r;
    }
    return spandrel_phi_gl10(un, vn, rn, false);
}
"#,
    include_str!("sdf_shadow_blur.wgsl")
);
const WGSL_SDF_SHADOW_BLUR_GL10: &str = concat!(
    include_str!("sdf_common.wgsl"),
    r#"
fn spandrel_phi_eval(un: f32, vn: f32, rn: f32) -> f32 {
    return spandrel_phi_gl10(un, vn, rn, rn <= 4.0);
}
"#,
    include_str!("sdf_shadow_blur.wgsl")
);
const WGSL_SDF_SHADOW_SHARP_OFFSET: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_shadow_sharp_offset.wgsl")
);
const WGSL_SDF_SPRITE: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_sprite.wgsl")
);
const WGSL_SDF_LAYER: &str = concat!(
    include_str!("sdf_common.wgsl"),
    include_str!("sdf_layer.wgsl")
);
const WGSL_SDF_CLEAR: &str = concat!(
    include_str!("sdf_common.wgsl"),
    r#"
@vertex
fn vs_clear(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = select(-1.0, 3.0, vi == 1u);
    let y = select(-1.0, 3.0, vi == 2u);
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_clear() -> @location(0) vec4<f32> {
    return u_vp.clear_color;
}
"#
);

const QUAD_STRIDE: u64 = 112;
const SHADOW_STRIDE: u64 = 112;
pub(super) const SPRITE_STRIDE: u64 = 80;
const LAYER_BLIT_STRIDE: u64 = 64;
const VIEWPORT_UNIFORM_SIZE: u64 = 48;
const INTEGRAL_CAP_STEPS: u32 = 16;

const fn f32x4_attr(slot: u32) -> VertexAttribute {
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: (slot as u64) * 16,
        shader_location: slot,
    }
}

const QUAD_ATTRS: [VertexAttribute; 7] = [
    f32x4_attr(0),
    f32x4_attr(1),
    f32x4_attr(2),
    f32x4_attr(3),
    f32x4_attr(4),
    f32x4_attr(5),
    f32x4_attr(6),
];

const SHADOW_ATTRS: [VertexAttribute; 7] = QUAD_ATTRS;

pub(super) const SPRITE_ATTRS: [VertexAttribute; 5] = [
    f32x4_attr(0),
    f32x4_attr(1),
    f32x4_attr(2),
    f32x4_attr(3),
    f32x4_attr(4),
];

const LAYER_BLIT_ATTRS: [VertexAttribute; 4] =
    [f32x4_attr(0), f32x4_attr(1), f32x4_attr(2), f32x4_attr(3)];

/// 圆角矩形渲染管线分流类别（未出现虚线边框时永不编译虚线特化 PSO）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QuadKind {
    /// 纯色、实线边框或 2-stop 线性渐变（`mode <= 2.5`）。
    Basic,
    /// 闭合环精确解析虚线边框（`mode > 2.5`）。
    Dashed,
}

/// 阴影渲染管线分流类别（覆盖外阴影与 `inset` 内阴影；同类型连续实例自动合批，未用到的类别永不编译 PSO）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShadowKind {
    /// 闭式单调包含锐利环（`C ⊆ S` / `S ⊆ C`）或无圆角矩形平移锐利阴影。
    Ring,
    /// Spandrel 卷积分解高斯模糊外/内阴影（`sigma > 1e-4`）。
    Blur,
    /// 偏移圆角锐利外/内阴影（非单调包含且存在圆角）。
    SharpOffset,
}

/// 单个实例化 SDF 圆角矩形 / 边框 / 线性渐变图元（112 B）。
#[derive(Clone, Copy, Debug)]
pub(super) struct QuadInstance {
    pub(super) bounds: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) radii: [f32; 4],
    pub(super) border_widths: [f32; 4],
    pub(super) bg_color: [f32; 4],
    pub(super) border_or_bg2: [f32; 4],
    pub(super) extra: [f32; 4],
}

/// 单个实例化 SDF 阴影图元（112 B 顶点数据 + 管线分流类别与内外阴影标识）。
#[derive(Clone, Copy, Debug)]
pub(super) struct ShadowInstance {
    pub(super) kind: ShadowKind,
    pub(super) is_inset: bool,
    pub(super) shadow_bounds: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) cutout_bounds: [f32; 4],
    pub(super) cutout_radii: [f32; 4],
    pub(super) color: [f32; 4],
    /// `[sigma, pad_px, flags, 0.0]`（Ring: `flags > 0.5` 为无圆角矩形差；Blur: `flags > 0.5` 为 `inset` 内阴影）。
    pub(super) params: [f32; 4],
    /// 四角独立圆形阴影半径 `[tl, tr, br, bl]`。
    pub(super) shadow_radii: [f32; 4],
}

/// 单个实例化多页图集字形或仿射旋转图标精灵图元（80 B 顶点数据 + 所属图集页索引）。
#[derive(Clone, Copy, Debug)]
pub(super) struct SpriteInstance {
    /// 所属图集池格式分类（`MaskR8` / `ColorRgba8`）。
    pub(super) page_kind: AtlasPageKind,
    /// 所属多页图集页索引。
    pub(super) page: u16,
    /// `[origin_x, origin_y, axis_x.x, axis_x.y]`（物理像素）。
    pub(super) origin_axis_x: [f32; 4],
    /// `[axis_y.x, axis_y.y, use_linear (> 0.5 双线性), mode (0 = R8 掩码着色, 1 = RGBA 预乘彩色)]`。
    pub(super) axis_y_flags: [f32; 4],
    /// `[u0, v0, u1, v1]`（1024×1024 图集归一化 UV）。
    pub(super) uv_rect: [f32; 4],
    /// 物理像素裁剪盒 `[x0, y0, x1, y1]`。
    pub(super) clip_rect: [f32; 4],
    /// 直通 RGBA 颜色 `[0..1]`（`mode = 1` 时忽略）。
    pub(super) color: [f32; 4],
}

/// 单个纯 SDF 隔离不透明度组离屏贴回图元（64 B）。
#[derive(Clone, Copy, Debug)]
pub(super) struct LayerBlitInstance {
    pub(super) dst_rect: [f32; 4],
    pub(super) uv_rect: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) params: [f32; 4],
}

/// 单个 SDF 阶段内的保序合批绘制段（保持阴影、矩形、图像、精灵与不透明度贴回之间的精确 Z-order）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SdfDrawRun {
    Quads {
        kind: QuadKind,
        range: Range<u32>,
    },
    Shadows {
        kind: ShadowKind,
        range: Range<u32>,
    },
    Sprites {
        page_kind: AtlasPageKind,
        page: u16,
        range: Range<u32>,
    },
    Images {
        texture_id: u64,
        range: Range<u32>,
    },
    LayerBlits(Range<u32>),
}

/// 指示实例推送目标阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SdfPassTarget {
    Pre,
    Post,
    Opacity,
}

/// 一帧内 Pre-Vello、Post-Vello 与离屏不透明度三个阶段共用的实例字节暂存缓冲与绘制段清单。
#[derive(Default)]
pub(super) struct SdfBatchBuffers {
    quad_bytes: Vec<u8>,
    shadow_bytes: Vec<u8>,
    sprite_bytes: Vec<u8>,
    image_bytes: Vec<u8>,
    layer_blit_bytes: Vec<u8>,
    quad_count: u32,
    shadow_count: u32,
    sprite_count: u32,
    image_count: u32,
    layer_blit_count: u32,
    pub(super) pre_runs: Vec<SdfDrawRun>,
    pub(super) post_runs: Vec<SdfDrawRun>,
    pub(super) opacity_runs: Vec<SdfDrawRun>,
}

impl SdfBatchBuffers {
    pub(super) fn clear(&mut self) {
        self.quad_bytes.clear();
        self.shadow_bytes.clear();
        self.sprite_bytes.clear();
        self.image_bytes.clear();
        self.layer_blit_bytes.clear();
        self.quad_count = 0;
        self.shadow_count = 0;
        self.sprite_count = 0;
        self.image_count = 0;
        self.layer_blit_count = 0;
        self.pre_runs.clear();
        self.post_runs.clear();
        self.opacity_runs.clear();
    }

    pub(super) fn has_pre(&self) -> bool {
        !self.pre_runs.is_empty()
    }

    pub(super) fn has_post(&self) -> bool {
        !self.post_runs.is_empty()
    }

    pub(super) fn has_opacity(&self) -> bool {
        !self.opacity_runs.is_empty()
    }

    fn runs_mut(&mut self, target: SdfPassTarget) -> &mut Vec<SdfDrawRun> {
        match target {
            SdfPassTarget::Pre => &mut self.pre_runs,
            SdfPassTarget::Post => &mut self.post_runs,
            SdfPassTarget::Opacity => &mut self.opacity_runs,
        }
    }

    pub(super) fn push_quad_to(&mut self, target: SdfPassTarget, inst: QuadInstance) {
        let idx = self.quad_count;
        self.quad_count += 1;
        pack_quad(&mut self.quad_bytes, inst);
        let kind = if inst.extra[0] > 2.5 {
            QuadKind::Dashed
        } else {
            QuadKind::Basic
        };
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Quads {
            kind: last_kind,
            range,
        }) = runs.last_mut()
            && *last_kind == kind
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Quads {
                kind,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_shadow_to(&mut self, target: SdfPassTarget, inst: ShadowInstance) {
        let idx = self.shadow_count;
        self.shadow_count += 1;
        pack_shadow(&mut self.shadow_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Shadows { kind, range }) = runs.last_mut()
            && *kind == inst.kind
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Shadows {
                kind: inst.kind,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_sprite_to(&mut self, target: SdfPassTarget, inst: SpriteInstance) {
        let idx = self.sprite_count;
        self.sprite_count += 1;
        pack_sprite(&mut self.sprite_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Sprites {
            page_kind,
            page,
            range,
        }) = runs.last_mut()
            && *page_kind == inst.page_kind
            && *page == inst.page
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Sprites {
                page_kind: inst.page_kind,
                page: inst.page,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_image_to(&mut self, target: SdfPassTarget, inst: ImageInstance) {
        let idx = self.image_count;
        self.image_count += 1;
        pack_image(&mut self.image_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Images { texture_id, range }) = runs.last_mut()
            && *texture_id == inst.texture_id
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Images {
                texture_id: inst.texture_id,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_layer_blit_to(&mut self, target: SdfPassTarget, inst: LayerBlitInstance) {
        let idx = self.layer_blit_count;
        self.layer_blit_count += 1;
        pack_layer_blit(&mut self.layer_blit_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::LayerBlits(range)) = runs.last_mut()
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::LayerBlits(idx..(idx + 1)));
        }
    }

    pub(super) const fn total_quads(&self) -> u32 {
        self.quad_count
    }

    pub(super) const fn total_shadows(&self) -> u32 {
        self.shadow_count
    }

    pub(super) const fn total_sprites(&self) -> u32 {
        self.sprite_count
    }

    pub(super) const fn total_images(&self) -> u32 {
        self.image_count
    }

    pub(super) const fn total_layer_blits(&self) -> u32 {
        self.layer_blit_count
    }

    pub(super) fn draw_run_count(&self) -> u32 {
        (self.pre_runs.len() + self.post_runs.len() + self.opacity_runs.len()) as u32
    }
}

#[inline]
fn push_vec4(out: &mut Vec<u8>, v: [f32; 4]) {
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
}

fn pack_quad(out: &mut Vec<u8>, q: QuadInstance) {
    push_vec4(out, q.bounds);
    push_vec4(out, q.clip_rect);
    push_vec4(out, q.radii);
    push_vec4(out, q.border_widths);
    push_vec4(out, q.bg_color);
    push_vec4(out, q.border_or_bg2);
    push_vec4(out, q.extra);
}

fn pack_shadow(out: &mut Vec<u8>, s: ShadowInstance) {
    push_vec4(out, s.shadow_bounds);
    push_vec4(out, s.clip_rect);
    push_vec4(out, s.cutout_bounds);
    push_vec4(out, s.cutout_radii);
    push_vec4(out, s.color);
    push_vec4(out, s.params);
    push_vec4(out, s.shadow_radii);
}

fn pack_sprite(out: &mut Vec<u8>, s: SpriteInstance) {
    push_vec4(out, s.origin_axis_x);
    push_vec4(out, s.axis_y_flags);
    push_vec4(out, s.uv_rect);
    push_vec4(out, s.clip_rect);
    push_vec4(out, s.color);
}

fn pack_layer_blit(out: &mut Vec<u8>, b: LayerBlitInstance) {
    push_vec4(out, b.dst_rect);
    push_vec4(out, b.uv_rect);
    push_vec4(out, b.clip_rect);
    push_vec4(out, b.params);
}

fn pack_viewport_uniform(
    tw: u32,
    th: u32,
    clear_rgba: [u8; 4],
) -> [u8; VIEWPORT_UNIFORM_SIZE as usize] {
    let mut vp_bytes = [0_u8; VIEWPORT_UNIFORM_SIZE as usize];
    let vals = [2.0 / tw as f32, 2.0 / th as f32, tw as f32, th as f32];
    for (i, v) in vals.iter().enumerate() {
        vp_bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    vp_bytes[16..20].copy_from_slice(&INTEGRAL_CAP_STEPS.to_le_bytes());
    let a = f32::from(clear_rgba[3]) / 255.0;
    let clear_pm = [
        (f32::from(clear_rgba[0]) / 255.0) * a,
        (f32::from(clear_rgba[1]) / 255.0) * a,
        (f32::from(clear_rgba[2]) / 255.0) * a,
        a,
    ];
    for (i, v) in clear_pm.iter().enumerate() {
        vp_bytes[32 + i * 4..32 + (i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    vp_bytes
}

fn create_quad_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    format: TextureFormat,
    kind: QuadKind,
) -> RenderPipelineId {
    let (shader_label, pipe_label, wgsl) = match kind {
        QuadKind::Basic => (
            "zenui sdf quad shader",
            "zenui sdf quad pipeline",
            WGSL_SDF_QUAD,
        ),
        QuadKind::Dashed => (
            "zenui sdf quad dashed shader",
            "zenui sdf quad dashed pipeline",
            WGSL_SDF_QUAD_DASHED,
        ),
    };
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(pipe_label),
            bind_slot_layouts: &[vp_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some(shader_label),
                source: ShaderSourcePayload::Wgsl(wgsl),
                vertex_entry: Some("vs_quad"),
                fragment_entry: Some("fs_quad"),
                compute_entry: None,
                sha256: None,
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
            depth_stencil: None,
        })
        .expect("sdf quad pipeline")
}

fn create_shadow_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    spandrel_bgl: Option<BindSlotLayoutId>,
    format: TextureFormat,
    kind: ShadowKind,
) -> RenderPipelineId {
    let (label, fs_entry, wgsl) = match kind {
        ShadowKind::Ring => (
            "zenui sdf shadow ring",
            "fs_shadow_ring",
            WGSL_SDF_SHADOW_RING,
        ),
        ShadowKind::Blur => match spandrel_bgl {
            Some(_) => (
                "zenui sdf shadow blur spandrel lut",
                "fs_shadow_blur",
                WGSL_SDF_SHADOW_BLUR_LUT,
            ),
            None => (
                "zenui sdf shadow blur spandrel gl10",
                "fs_shadow_blur",
                WGSL_SDF_SHADOW_BLUR_GL10,
            ),
        },
        ShadowKind::SharpOffset => (
            "zenui sdf shadow sharp offset",
            "fs_shadow_sharp_offset",
            WGSL_SDF_SHADOW_SHARP_OFFSET,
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
                source: ShaderSourcePayload::Wgsl(wgsl),
                vertex_entry: Some("vs_shadow"),
                fragment_entry: Some(fs_entry),
                compute_entry: None,
                sha256: None,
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
            depth_stencil: None,
        })
        .expect("sdf shadow pipeline")
}

fn create_sprite_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    atlas_bgl: BindSlotLayoutId,
    format: TextureFormat,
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
                array_stride: SPRITE_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &SPRITE_ATTRS,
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

fn create_clear_pipeline(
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
                source: ShaderSourcePayload::Wgsl(WGSL_SDF_CLEAR),
                vertex_entry: Some("vs_clear"),
                fragment_entry: Some("fs_clear"),
                compute_entry: None,
                sha256: None,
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

fn create_layer_blit_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    layer_bgl: BindSlotLayoutId,
    format: TextureFormat,
) -> RenderPipelineId {
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf layer blit pipeline"),
            bind_slot_layouts: &[vp_bgl, layer_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf layer blit shader"),
                source: ShaderSourcePayload::Wgsl(WGSL_SDF_LAYER),
                vertex_entry: Some("vs_layer_blit"),
                fragment_entry: Some("fs_layer_blit"),
                compute_entry: None,
                sha256: None,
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
            depth_stencil: None,
        })
        .expect("sdf layer blit pipeline")
}

/// 挂在 [`super::GpuRenderer`] 内的按需懒编译原生 GPU SDF 管线与持久化实例缓冲。
pub(super) struct SdfPipelines {
    device: WgpuDevice,
    format: TextureFormat,
    vp_bgl: BindSlotLayoutId,
    atlas_bgl: BindSlotLayoutId,
    layer_bgl: BindSlotLayoutId,
    use_spandrel_lut: bool,
    spandrel_bgl: Option<BindSlotLayoutId>,
    spandrel_lut: Option<SpandrelLutGpu>,
    quad_pipeline: Option<RenderPipelineId>,
    quad_dashed_pipeline: Option<RenderPipelineId>,
    shadow_ring_pipeline: Option<RenderPipelineId>,
    shadow_blur_pipeline: Option<RenderPipelineId>,
    shadow_sharp_offset_pipeline: Option<RenderPipelineId>,
    sprite_pipeline: Option<RenderPipelineId>,
    lcd_text_pipeline: Option<RenderPipelineId>,
    image_pipeline: Option<RenderPipelineId>,
    clear_pipeline: Option<RenderPipelineId>,
    layer_blit_pipeline: Option<RenderPipelineId>,
    viewport_buffer: BufferId,
    viewport_bg: BindGroupId,
    last_vp_key: (u32, u32, [u8; 4]),
    opacity_vp_buffer: BufferId,
    opacity_vp_bg: BindGroupId,
    last_opacity_size: (u32, u32),
    quad_buffer: Option<BufferId>,
    quad_capacity: u64,
    shadow_buffer: Option<BufferId>,
    shadow_capacity: u64,
    sprite_buffer: Option<BufferId>,
    sprite_capacity: u64,
    image_buffer: Option<BufferId>,
    image_capacity: u64,
    layer_blit_buffer: Option<BufferId>,
    layer_blit_capacity: u64,
}

impl Drop for SdfPipelines {
    fn drop(&mut self) {
        for p in [
            self.quad_pipeline,
            self.quad_dashed_pipeline,
            self.shadow_ring_pipeline,
            self.shadow_blur_pipeline,
            self.shadow_sharp_offset_pipeline,
            self.sprite_pipeline,
            self.lcd_text_pipeline,
            self.image_pipeline,
            self.clear_pipeline,
            self.layer_blit_pipeline,
        ]
        .into_iter()
        .flatten()
        {
            self.device.destroy_render_pipeline(p);
        }
        // 子资源（3D LUT 绑定组/采样器/视图/纹理）必须在父 `spandrel_bgl` 之前销毁。
        self.spandrel_lut = None;
        self.device.destroy_bind_group(self.viewport_bg);
        self.device.destroy_bind_group(self.opacity_vp_bg);
        self.device.destroy_buffer(self.viewport_buffer);
        self.device.destroy_buffer(self.opacity_vp_buffer);
        for b in [
            self.quad_buffer,
            self.shadow_buffer,
            self.sprite_buffer,
            self.image_buffer,
            self.layer_blit_buffer,
        ]
        .into_iter()
        .flatten()
        {
            self.device.destroy_buffer(b);
        }
        self.device.destroy_bind_slot_layout(self.vp_bgl);
        self.device.destroy_bind_slot_layout(self.atlas_bgl);
        self.device.destroy_bind_slot_layout(self.layer_bgl);
        if let Some(bgl) = self.spandrel_bgl {
            self.device.destroy_bind_slot_layout(bgl);
        }
    }
}

impl SdfPipelines {
    pub(super) fn new(device: &WgpuDevice, format: TextureFormat) -> Self {
        let caps = device.capabilities();
        let use_spandrel_lut =
            caps.r16_float_linear_filtering && caps.max_texture_dimension_3d >= SPANDREL_LUT_UV_DIM;
        Self::new_with_spandrel_mode(device, format, use_spandrel_lut)
    }

    pub(super) fn new_with_spandrel_mode(
        device: &WgpuDevice,
        format: TextureFormat,
        use_spandrel_lut: bool,
    ) -> Self {
        let vp_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui sdf viewport bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: false,
                        min_size: VIEWPORT_UNIFORM_SIZE,
                    },
                }],
            })
            .expect("sdf viewport bgl");
        let atlas_bgl = SdfMaskAtlas::create_bind_group_layout(device);
        let layer_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui sdf layer blit bgl"),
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
            .expect("sdf layer blit bgl");
        let make_vp = |label_buf, label_bg| {
            let buffer = device
                .create_buffer(&BufferDescriptor {
                    label: Some(label_buf),
                    size: VIEWPORT_UNIFORM_SIZE,
                    usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                })
                .expect("sdf viewport buffer");
            let bg = device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some(label_bg),
                    layout: vp_bgl,
                    entries: &[BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer,
                            offset: 0,
                            size: Some(VIEWPORT_UNIFORM_SIZE),
                        },
                    }],
                })
                .expect("sdf viewport bg");
            (buffer, bg)
        };
        let (viewport_buffer, viewport_bg) =
            make_vp("zenui sdf viewport ubo", "zenui sdf viewport bg");
        let (opacity_vp_buffer, opacity_vp_bg) =
            make_vp("zenui sdf opacity vp ubo", "zenui sdf opacity vp bg");

        Self {
            device: device.clone(),
            format,
            vp_bgl,
            atlas_bgl,
            layer_bgl,
            use_spandrel_lut,
            spandrel_bgl: None,
            spandrel_lut: None,
            quad_pipeline: None,
            quad_dashed_pipeline: None,
            shadow_ring_pipeline: None,
            shadow_blur_pipeline: None,
            shadow_sharp_offset_pipeline: None,
            sprite_pipeline: None,
            lcd_text_pipeline: None,
            image_pipeline: None,
            clear_pipeline: None,
            layer_blit_pipeline: None,
            viewport_buffer,
            viewport_bg,
            last_vp_key: (0, 0, [0; 4]),
            opacity_vp_buffer,
            opacity_vp_bg,
            last_opacity_size: (0, 0),
            quad_buffer: None,
            quad_capacity: 0,
            shadow_buffer: None,
            shadow_capacity: 0,
            sprite_buffer: None,
            sprite_capacity: 0,
            image_buffer: None,
            image_capacity: 0,
            layer_blit_buffer: None,
            layer_blit_capacity: 0,
        }
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    pub(super) const fn viewport_bg(&self) -> BindGroupId {
        self.viewport_bg
    }

    #[cfg(test)]
    pub(super) const fn viewport_bg_layout(&self) -> BindSlotLayoutId {
        self.vp_bgl
    }

    pub(super) const fn atlas_bgl(&self) -> BindSlotLayoutId {
        self.atlas_bgl
    }

    pub(super) const fn layer_bgl(&self) -> BindSlotLayoutId {
        self.layer_bgl
    }

    pub(super) fn ensure_image_pipeline(&mut self) -> RenderPipelineId {
        *self.image_pipeline.get_or_insert_with(|| {
            create_image_pipeline(&self.device, self.vp_bgl, self.atlas_bgl, self.format)
        })
    }

    pub(super) fn upload_viewport_for_size(
        &mut self,
        target_tex_size: (u32, u32),
        clear_rgba: [u8; 4],
    ) {
        let tw = target_tex_size.0.max(1);
        let th = target_tex_size.1.max(1);
        let vp_key = (tw, th, clear_rgba);
        if self.last_vp_key != vp_key {
            let vp_bytes = pack_viewport_uniform(tw, th, clear_rgba);
            self.device
                .write_buffer(self.viewport_buffer, 0, &vp_bytes)
                .expect("sdf viewport upload");
            self.last_vp_key = vp_key;
        }
    }

    fn ensure_pipelines_for_runs(&mut self, runs: &[SdfDrawRun]) {
        for run in runs {
            match run {
                SdfDrawRun::Quads { kind, range } if range.start < range.end => {
                    let slot = match kind {
                        QuadKind::Basic => &mut self.quad_pipeline,
                        QuadKind::Dashed => &mut self.quad_dashed_pipeline,
                    };
                    if slot.is_none() {
                        *slot = Some(create_quad_pipeline(
                            &self.device,
                            self.vp_bgl,
                            self.format,
                            *kind,
                        ));
                    }
                }
                SdfDrawRun::Shadows { kind, range } if range.start < range.end => {
                    let spandrel_bgl = if *kind == ShadowKind::Blur && self.use_spandrel_lut {
                        let bgl = *self.spandrel_bgl.get_or_insert_with(|| {
                            SpandrelLutGpu::create_bind_group_layout(&self.device)
                        });
                        self.spandrel_lut
                            .get_or_insert_with(|| SpandrelLutGpu::new(&self.device, bgl));
                        Some(bgl)
                    } else {
                        None
                    };
                    let slot = match kind {
                        ShadowKind::Ring => &mut self.shadow_ring_pipeline,
                        ShadowKind::Blur => &mut self.shadow_blur_pipeline,
                        ShadowKind::SharpOffset => &mut self.shadow_sharp_offset_pipeline,
                    };
                    if slot.is_none() {
                        *slot = Some(create_shadow_pipeline(
                            &self.device,
                            self.vp_bgl,
                            spandrel_bgl,
                            self.format,
                            *kind,
                        ));
                    }
                }
                SdfDrawRun::Sprites {
                    page_kind, range, ..
                } if range.start < range.end => {
                    if *page_kind == AtlasPageKind::LcdRgba8 {
                        if self.lcd_text_pipeline.is_none() {
                            self.lcd_text_pipeline = create_lcd_text_pipeline(
                                &self.device,
                                self.vp_bgl,
                                self.atlas_bgl,
                                self.format,
                                &SPRITE_ATTRS,
                                SPRITE_STRIDE,
                            );
                        }
                    } else if self.sprite_pipeline.is_none() {
                        self.sprite_pipeline = Some(create_sprite_pipeline(
                            &self.device,
                            self.vp_bgl,
                            self.atlas_bgl,
                            self.format,
                        ));
                    }
                }
                SdfDrawRun::Images { range, .. } if range.start < range.end => {
                    let _ = self.ensure_image_pipeline();
                }
                SdfDrawRun::LayerBlits(range)
                    if range.start < range.end && self.layer_blit_pipeline.is_none() =>
                {
                    self.layer_blit_pipeline = Some(create_layer_blit_pipeline(
                        &self.device,
                        self.vp_bgl,
                        self.layer_bgl,
                        self.format,
                    ));
                }
                _ => {}
            }
        }
    }

    pub(super) fn ensure_clear_pipeline(&mut self) {
        if self.clear_pipeline.is_none() {
            self.clear_pipeline = Some(create_clear_pipeline(
                &self.device,
                self.vp_bgl,
                self.format,
            ));
        }
    }

    /// 按需编译本帧实际命中的管线并一次性上传全部 Pre/Post/Opacity 实例与视口 Uniform（稳态零缓冲重建）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn upload_frame(
        &mut self,
        target_tex_size: (u32, u32),
        clear_rgba: [u8; 4],
        opacity_tex_size: Option<(u32, u32)>,
        need_scissor_clear: bool,
        batches: &SdfBatchBuffers,
    ) {
        self.ensure_pipelines_for_runs(&batches.pre_runs);
        self.ensure_pipelines_for_runs(&batches.post_runs);
        self.ensure_pipelines_for_runs(&batches.opacity_runs);
        if need_scissor_clear {
            self.ensure_clear_pipeline();
        }

        self.upload_viewport_for_size(target_tex_size, clear_rgba);

        if let Some((ow, oh)) = opacity_tex_size {
            let ow = ow.max(1);
            let oh = oh.max(1);
            if self.last_opacity_size != (ow, oh) {
                let vp_bytes = pack_viewport_uniform(ow, oh, [0, 0, 0, 0]);
                self.device
                    .write_buffer(self.opacity_vp_buffer, 0, &vp_bytes)
                    .expect("sdf opacity viewport upload");
                self.last_opacity_size = (ow, oh);
            }
        }

        upload_instance_buffer(
            &self.device,
            &mut self.quad_buffer,
            &mut self.quad_capacity,
            &batches.quad_bytes,
            QUAD_STRIDE * 64,
            "zenui sdf quad instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.shadow_buffer,
            &mut self.shadow_capacity,
            &batches.shadow_bytes,
            SHADOW_STRIDE * 32,
            "zenui sdf shadow instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.sprite_buffer,
            &mut self.sprite_capacity,
            &batches.sprite_bytes,
            SPRITE_STRIDE * 128,
            "zenui sdf sprite instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.image_buffer,
            &mut self.image_capacity,
            &batches.image_bytes,
            IMAGE_STRIDE * 16,
            "zenui sdf image instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.layer_blit_buffer,
            &mut self.layer_blit_capacity,
            &batches.layer_blit_bytes,
            LAYER_BLIT_STRIDE * 16,
            "zenui sdf layer blit instances",
        );
    }

    /// 录制纯 SDF 隔离不透明度组的离屏预渲染阶段（单次透明清屏 `RenderPass`）。
    pub(super) fn encode_opacity_pass(
        &self,
        recorder: &mut impl CommandRecorder,
        opacity_view: TextureViewId,
        runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
    ) {
        if runs.is_empty() {
            return;
        }
        let att = ColorAttachment {
            view: opacity_view,
            load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf opacity pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        });
        self.record_runs_into_pass(recorder, self.opacity_vp_bg, runs, atlas, image_bgs, None);
        recorder.end_render_pass();
    }

    /// 录制单阶段（Pre-Vello 或 Post-Vello）全部 SDF 绘制段进单个 `RenderPass`。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_runs(
        &self,
        recorder: &mut impl CommandRecorder,
        target_view: TextureViewId,
        opacity_class: TargetOpacityClass,
        clear_color: Option<ClearColor>,
        runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        layer_bg: Option<BindGroupId>,
    ) {
        if runs.is_empty() && clear_color.is_none() {
            return;
        }
        let load_op = match clear_color {
            Some(c) => LoadOp::Clear(c),
            None => LoadOp::Load,
        };
        let att = ColorAttachment {
            view: target_view,
            load_op,
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class,
        });
        if !runs.is_empty() {
            self.record_runs_into_pass(
                recorder,
                self.viewport_bg,
                runs,
                atlas,
                image_bgs,
                layer_bg,
            );
        }
        recorder.end_render_pass();
    }

    /// 零 `scratch` 局部提交路径：在 `persistent` 纹理上通过单次 `LoadOp::Load` `RenderPass`
    /// 逐个不相交脏矩形执行硬件裁剪清屏 + SDF 重放，杜绝脏区外像素误写或二次混合。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_runs_scissored(
        &self,
        recorder: &mut impl CommandRecorder,
        target_view: TextureViewId,
        opacity_class: TargetOpacityClass,
        clear_rects: &[[u32; 4]],
        pre_runs: &[SdfDrawRun],
        post_runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        layer_bg: Option<BindGroupId>,
    ) {
        if clear_rects.is_empty() {
            return;
        }
        let clear_pipe = self.clear_pipeline.expect("sdf clear pipeline ready");
        let att = ColorAttachment {
            view: target_view,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf scissored partial pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class,
        });
        for &[x, y, w, h] in clear_rects {
            if w == 0 || h == 0 {
                continue;
            }
            recorder.set_scissor_rect(RectU32::new(x, y, w, h));
            recorder.set_pipeline(clear_pipe);
            recorder.set_bind_slots(0, self.viewport_bg, &[]);
            recorder.draw(0..3, 0..1);
            if !pre_runs.is_empty() {
                self.record_runs_into_pass(
                    recorder,
                    self.viewport_bg,
                    pre_runs,
                    atlas,
                    image_bgs,
                    layer_bg,
                );
            }
            if !post_runs.is_empty() {
                self.record_runs_into_pass(
                    recorder,
                    self.viewport_bg,
                    post_runs,
                    atlas,
                    image_bgs,
                    layer_bg,
                );
            }
        }
        recorder.end_render_pass();
    }

    fn record_runs_into_pass(
        &self,
        recorder: &mut impl CommandRecorder,
        vp_bg: BindGroupId,
        runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        layer_bg: Option<BindGroupId>,
    ) {
        recorder.set_bind_slots(0, vp_bg, &[]);
        // `0 = None, 1 = QuadBasic, 2 = Ring, 3 = Blur, 4 = SharpOffset, 5 = Sprite, 6 = LayerBlit, 7 = QuadDashed, 8 = Image`
        let mut active_pipe = 0_u8;
        let mut active_vb = 0_u8;
        let mut active_bg1: Option<BindGroupId> = None;
        for run in runs {
            match run {
                SdfDrawRun::Quads { kind, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let (pipe_id, pipe) = match kind {
                        QuadKind::Basic => (1_u8, self.quad_pipeline.expect("quad pipeline ready")),
                        QuadKind::Dashed => (
                            7_u8,
                            self.quad_dashed_pipeline
                                .expect("quad dashed pipeline ready"),
                        ),
                    };
                    if active_pipe != pipe_id {
                        recorder.set_pipeline(pipe);
                        active_pipe = pipe_id;
                    }
                    if active_vb != 1 {
                        recorder.set_vertex_buffer(
                            0,
                            self.quad_buffer.expect("quad buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 1;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::Shadows { kind, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let (pipe_id, pipe) = match kind {
                        ShadowKind::Ring => (
                            2_u8,
                            self.shadow_ring_pipeline
                                .expect("shadow ring pipeline ready"),
                        ),
                        ShadowKind::Blur => (
                            3_u8,
                            self.shadow_blur_pipeline
                                .expect("shadow blur pipeline ready"),
                        ),
                        ShadowKind::SharpOffset => (
                            4_u8,
                            self.shadow_sharp_offset_pipeline
                                .expect("shadow sharp offset pipeline ready"),
                        ),
                    };
                    if active_pipe != pipe_id {
                        recorder.set_pipeline(pipe);
                        active_pipe = pipe_id;
                    }
                    if *kind == ShadowKind::Blur && self.use_spandrel_lut {
                        let bg = self
                            .spandrel_lut
                            .as_ref()
                            .expect("spandrel lut ready")
                            .bind_group();
                        if active_bg1 != Some(bg) {
                            recorder.set_bind_slots(1, bg, &[]);
                            active_bg1 = Some(bg);
                        }
                    }
                    if active_vb != 2 {
                        recorder.set_vertex_buffer(
                            0,
                            self.shadow_buffer.expect("shadow buffer ready"),
                            0,
                            None,
                        );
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
                    let (pipe_id, pipe) = if *page_kind == AtlasPageKind::LcdRgba8 {
                        let Some(p) = self.lcd_text_pipeline else {
                            continue;
                        };
                        (9_u8, p)
                    } else {
                        (5_u8, self.sprite_pipeline.expect("sprite pipeline ready"))
                    };
                    if active_pipe != pipe_id {
                        recorder.set_pipeline(pipe);
                        active_pipe = pipe_id;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 3 {
                        recorder.set_vertex_buffer(
                            0,
                            self.sprite_buffer.expect("sprite buffer ready"),
                            0,
                            None,
                        );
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
                        recorder.set_pipeline(self.image_pipeline.expect("image pipeline ready"));
                        active_pipe = 8;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 5 {
                        recorder.set_vertex_buffer(
                            0,
                            self.image_buffer.expect("image buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 5;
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
                        recorder.set_pipeline(
                            self.layer_blit_pipeline.expect("layer blit pipeline ready"),
                        );
                        active_pipe = 6;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 4 {
                        recorder.set_vertex_buffer(
                            0,
                            self.layer_blit_buffer.expect("layer blit buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 4;
                    }
                    recorder.draw(0..4, range.clone());
                }
            }
        }
    }
}

fn upload_instance_buffer(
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

/// 将 8-bit 直通（非预乘）RGBA 字节转换为与 `vello_gpu` `ClearSettings` 一致的预乘 [`ClearColor`]。
pub(super) fn premul_clear_color(rgba: [u8; 4]) -> ClearColor {
    ClearColor::from_straight_rgba8(rgba)
}

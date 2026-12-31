//! 懒编译仿射旋转/斜切/镜像椭圆与凸超椭圆圆角矩形管线与降级构建器（`#![forbid(unsafe_code)]`）。
//!
//! 覆盖所有可逆 2D 仿射变换（`rotate(...)`、`skew(...)`、`scale(-1, 1)` 及非等比缩放旋转）下的
//! 纯色背景、实线边框与 2-stop sRGB 线性渐变卡片，彻底消除旋转/斜切卡片回退 Tier-1 `SparseStrips`；
//! 仅当帧内实际出现仿射卡片时才懒编译 `SDF_QUAD_AFFINE` PSO，零常规启动编译开销。

use vello_common::kurbo::Rect as KurboRect;
use zenui_gpu::{
    BindSlotLayoutId, BlendMode, ColorTargetState, ColorWrites, PrimitiveTopology, RenderDevice,
    RenderPipelineDescriptor, RenderPipelineId, ShaderModuleDescriptor, ShaderSourcePayload,
    TextureFormat, VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, BlendModeVal, BorderStyleVal, FixedPercent, GradientColorSpace,
    GradientStopColor, GradientStopItem, GradientStopPos, LengthPercentage, LengthPercentageOrAuto,
    LinearGradientDirection,
};

use crate::paint::superellipse::pack_corner_p_pair;
use crate::paint::{CornerRadii, effective_border_widths, resolve_bg_box, resolve_bg_box_checked};
use crate::scene::{DisplayItem, PaintElement, PropertyTrees};

use super::aot_shaders;
use super::clip_chain::{
    ClipChainArena, ClipChainNode, build_pruned_clip_chain, tier0_local_radii_and_p,
};
use super::sdf_pipeline::rgba_to_target_f32;
use super::sdf_planner::{intersect_rect4, union_rect4};
use super::{RenderPalette, resolve_color};

/// 单个仿射圆角矩形顶点实例字节步长（10 × 16 B = 160 B）。
pub(super) const AFFINE_QUAD_STRIDE: u64 = 160;

const fn f32x4_attr(slot: u32) -> VertexAttribute {
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: (slot as u64) * 16,
        shader_location: slot,
    }
}

const AFFINE_QUAD_ATTRS: [VertexAttribute; 10] = [
    f32x4_attr(0),
    f32x4_attr(1),
    f32x4_attr(2),
    f32x4_attr(3),
    f32x4_attr(4),
    f32x4_attr(5),
    f32x4_attr(6),
    f32x4_attr(7),
    f32x4_attr(8),
    VertexAttribute {
        format: VertexFormat::Uint32x4,
        offset: 144,
        shader_location: 9,
    },
];

/// 单个仿射圆角矩形实例（160 B 顶点数据 + 预计算物理屏幕紧致 AABB）。
#[derive(Clone, Copy, Debug)]
pub(super) struct AffineQuadInstance {
    /// 物理屏幕紧致包围盒 `[x0, y0, x1, y1]`（供 CDBR 冲突检测与规划器合并边界，不写入 GPU 缓冲）。
    pub(super) screen_aabb: [f32; 4],
    /// `[local_w, local_h, mode (0=border-box, 1=padding-box, 2=2-stop grad), grad_s0]`
    pub(super) local_size_mode: [f32; 4],
    /// 物理屏幕裁剪盒 `[cx0, cy0, cx1, cy1]`
    pub(super) clip_rect: [f32; 4],
    /// `[inv_tx, inv_ty, inv_dx.x, inv_dx.y]`（物理屏幕 -> 局部 `[0..W, 0..H]` 逆仿射）
    pub(super) inv_origin_dx: [f32; 4],
    /// `[inv_dy.x, inv_dy.y, grad_gx, grad_gy]`
    pub(super) inv_dy_grad: [f32; 4],
    /// 局部四角水平半径 `[tl, tr, br, bl]`
    pub(super) radii_x: [f32; 4],
    /// 局部四角垂直半径 `[tl, tr, br, bl]`
    pub(super) radii_y: [f32; 4],
    /// 局部边框宽度 `[top, right, bottom, left]`（Mode 2.0 时 `.xy` 存 `[-dx, -dy]` 场景抖动偏移）
    pub(super) border_widths: [f32; 4],
    pub(super) bg_color: [f32; 4],
    pub(super) border_or_bg2: [f32; 4],
    /// `[clip_chain_start, clip_chain_count, pack_p(tl, tr), pack_p(br, bl)]`
    pub(super) shape_clip: [u32; 4],
}

impl AffineQuadInstance {
    /// 将仿射图元按屏幕偏移 `(dx, dy)` 平移至离屏不透明度槽位坐标系，保持逆矩阵与渐变抖动相位严格等价。
    pub(super) fn shift(&mut self, dx: f32, dy: f32, slot_clip: [f32; 4]) {
        self.screen_aabb[0] += dx;
        self.screen_aabb[1] += dy;
        self.screen_aabb[2] += dx;
        self.screen_aabb[3] += dy;
        self.clip_rect[0] += dx;
        self.clip_rect[1] += dy;
        self.clip_rect[2] += dx;
        self.clip_rect[3] += dy;
        self.clip_rect = intersect_rect4(self.clip_rect, slot_clip);
        // `p_loc(x' - dx, y' - dy) = (inv_t - dx * inv_dx - dy * inv_dy) + x' * inv_dx + y' * inv_dy`
        let inv_dx = [self.inv_origin_dx[2], self.inv_origin_dx[3]];
        let inv_dy = [self.inv_dy_grad[0], self.inv_dy_grad[1]];
        self.inv_origin_dx[0] -= dx * inv_dx[0] + dy * inv_dy[0];
        self.inv_origin_dx[1] -= dx * inv_dx[1] + dy * inv_dy[1];
        if self.local_size_mode[2] > 1.5 && self.local_size_mode[2] < 2.5 {
            self.local_size_mode[3] += dx * self.inv_dy_grad[2] + dy * self.inv_dy_grad[3];
            self.border_widths[0] -= dx;
            self.border_widths[1] -= dy;
        }
    }
}

pub(super) fn pack_affine_quad(out: &mut Vec<u8>, q: AffineQuadInstance) {
    for v in [
        q.local_size_mode,
        q.clip_rect,
        q.inv_origin_dx,
        q.inv_dy_grad,
        q.radii_x,
        q.radii_y,
        q.border_widths,
        q.bg_color,
        q.border_or_bg2,
    ] {
        for f in v {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    for u in q.shape_clip {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

pub(super) fn create_affine_quad_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    format: TextureFormat,
) -> RenderPipelineId {
    create_affine_quad_pipeline_with_depth(device, vp_bgl, format, None)
}

pub(super) fn create_affine_quad_pipeline_with_depth(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    format: TextureFormat,
    depth_stencil: Option<zenui_gpu::DepthStencilState>,
) -> RenderPipelineId {
    let shader = &aot_shaders::SDF_QUAD_AFFINE;
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui sdf quad affine pipeline"),
            bind_slot_layouts: &[vp_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui sdf quad affine shader"),
                source: ShaderSourcePayload::Aot(shader.payload()),
                vertex_entry: Some("vs_quad_affine"),
                fragment_entry: Some("fs_quad_affine"),
                compute_entry: None,
                sha256: Some(shader.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: AFFINE_QUAD_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &AFFINE_QUAD_ATTRS,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil,
        })
        .expect("sdf quad affine pipeline")
}

/// 局部盒到物理屏幕的逆仿射参数与紧致屏幕 AABB。
#[derive(Clone, Copy)]
struct LocalBoxInverse {
    inv_origin_dx: [f32; 4],
    inv_dy_xy: [f32; 2],
    screen_aabb: [f32; 4],
    max_scale: f32,
}

/// 子盒（`padding-box` / `content-box`）的逆仿射与裁剪链打包结果。
#[derive(Clone, Copy)]
struct SubBoxAffine {
    inv: LocalBoxInverse,
    radii_x: [f32; 4],
    radii_y: [f32; 4],
    shape_clip: [u32; 4],
}

/// 从物理仿射矩阵 `world_phys = [a, b, c, d, tx, ty]` 与局部盒 `[x0, y0, x1, y1]` 计算
/// [`LocalBoxInverse`]；奇异矩阵返回 `None`。
fn build_local_box_inverse(world_phys: [f32; 6], box_r: KurboRect) -> Option<LocalBoxInverse> {
    let w = box_r.width();
    let h = box_r.height();
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let a = f64::from(world_phys[0]);
    let b = f64::from(world_phys[1]);
    let c = f64::from(world_phys[2]);
    let d = f64::from(world_phys[3]);
    // 把局部盒原点 `(box_r.x0, box_r.y0)` 烘焙进正变换平移量，使局部盒固定为 `[0, W] × [0, H]`。
    let tx = f64::from(world_phys[4]) + a * box_r.x0 + c * box_r.y0;
    let ty = f64::from(world_phys[5]) + b * box_r.x0 + d * box_r.y0;
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() <= 1e-8 {
        return None;
    }
    let inv_det = 1.0 / det;
    // `M = [[a, c], [b, d]]`, `M^-1 = (1/det) * [[d, -c], [-b, a]]`
    let ia = d * inv_det;
    let ic = -c * inv_det;
    let ib = -b * inv_det;
    let id = a * inv_det;
    // `p_loc = M^-1 * (p_phys - t) = (-M^-1 * t) + x * (ia, ib) + y * (ic, id)`
    let inv_tx = -(ia * tx + ic * ty);
    let inv_ty = -(ib * tx + id * ty);
    if !(inv_tx.is_finite()
        && inv_ty.is_finite()
        && ia.is_finite()
        && ib.is_finite()
        && ic.is_finite()
        && id.is_finite())
    {
        return None;
    }
    let p00 = (tx, ty);
    let p10 = (tx + a * w, ty + b * w);
    let p01 = (tx + c * h, ty + d * h);
    let p11 = (p10.0 + c * h, p10.1 + d * h);
    let x0 = p00.0.min(p10.0).min(p01.0).min(p11.0) as f32;
    let y0 = p00.1.min(p10.1).min(p01.1).min(p11.1) as f32;
    let x1 = p00.0.max(p10.0).max(p01.0).max(p11.0) as f32;
    let y1 = p00.1.max(p10.1).max(p01.1).max(p11.1) as f32;
    // 用 `||col1|| + ||col2|| >= σ_max` 作为 2×2 谱范数严格上界，确保强斜切下 `r <= 4096` 门禁保守无漏判。
    let max_scale = (a.hypot(b) + c.hypot(d)) as f32;
    Some(LocalBoxInverse {
        inv_origin_dx: [inv_tx as f32, inv_ty as f32, ia as f32, ib as f32],
        inv_dy_xy: [ic as f32, id as f32],
        screen_aabb: [x0, y0, x1, y1],
        max_scale,
    })
}

/// 当仿射矩阵为轴对齐有符号缩放/镜像/90°倍数旋转时，将本地四角 `(rx, ry, p)` 精确映射至屏幕空间
/// `[TL, TR, BR, BL]`，使与祖先圆角重合的 `scale(-1, 1)` / `rotate(90°/180°/270°)` 卡片可被 `ClipChain`
/// 支配剪枝直接消去（零双倍变暗且留在 Tier-0）；任意旋转/斜切返回全零半径走保守剪枝。
fn map_affine_corners_for_pruning(
    world_phys: [f32; 6],
    rx: [f32; 4],
    ry: [f32; 4],
    cp: [f32; 4],
) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let [a, b, c, d, _, _] = world_phys;
    let mut srx = [0.0_f32; 4];
    let mut sry = [0.0_f32; 4];
    let mut scp = [0.0_f32; 4];
    if b.abs() < 1e-5 && c.abs() < 1e-5 && a.abs() > 1e-5 && d.abs() > 1e-5 {
        let sx = a.abs();
        let sy = d.abs();
        let flip_x = a < 0.0;
        let flip_y = d < 0.0;
        for lc in 0..4 {
            let lx_right = lc == 1 || lc == 2;
            let ly_bot = lc == 2 || lc == 3;
            let sc_right = lx_right ^ flip_x;
            let sc_bot = ly_bot ^ flip_y;
            let sc = match (sc_bot, sc_right) {
                (false, false) => 0,
                (false, true) => 1,
                (true, true) => 2,
                (true, false) => 3,
            };
            srx[sc] = rx[lc] * sx;
            sry[sc] = ry[lc] * sy;
            scp[sc] = cp[lc];
        }
        return (srx, sry, scp);
    }
    if a.abs() < 1e-5 && d.abs() < 1e-5 && b.abs() > 1e-5 && c.abs() > 1e-5 {
        let sx = c.abs();
        let sy = b.abs();
        for lc in 0..4 {
            let ux = lc == 1 || lc == 2;
            let uy = lc == 2 || lc == 3;
            let sc_right = (c > 0.0) == uy;
            let sc_bot = (b > 0.0) == ux;
            let sc = match (sc_bot, sc_right) {
                (false, false) => 0,
                (false, true) => 1,
                (true, true) => 2,
                (true, false) => 3,
            };
            srx[sc] = ry[lc] * sx;
            sry[sc] = rx[lc] * sy;
            scp[sc] = cp[lc];
        }
        return (srx, sry, scp);
    }
    ([0.0; 4], [0.0; 4], [0.0; 4])
}

/// 校验仿射卡片的祖先圆角裁剪是否可被全部支配剪枝消去：
/// - 剪枝后 `cc_ref.count == 0` 返回 `true`（留在 Tier-0 `sdf_quad_affine`，零双倍变暗）；
/// - 仍有未剪枝祖先圆角时回滚 `clip_arena` 并返回 `false`（回退 Tier-1 执行精确集合求交）。
#[allow(clippy::too_many_arguments)]
fn affine_clip_chain_prunes_empty(
    ancestor_clips: &[ClipChainNode],
    world_phys: [f32; 6],
    screen_aabb: [f32; 4],
    local_rx: [f32; 4],
    local_ry: [f32; 4],
    local_p: [f32; 4],
    clip_dedup_floor: usize,
    clip_arena: &mut ClipChainArena,
) -> bool {
    if ancestor_clips.is_empty() {
        return true;
    }
    let (prx, pry, pp) = map_affine_corners_for_pruning(world_phys, local_rx, local_ry, local_p);
    let len_before = clip_arena.len();
    let ok = build_pruned_clip_chain(
        ancestor_clips,
        screen_aabb,
        prx,
        pry,
        pp,
        clip_dedup_floor,
        clip_arena,
    )
    .is_some_and(|r| r.count == 0);
    if !ok {
        clip_arena.truncate(len_before);
    }
    ok
}

/// 尝试将旋转/斜切/镜像元素的背景、实线边框与 2-stop 线性渐变降级为 Tier-0 仿射 SDF 原语序列；
/// 遇到阴影、虚线/多色边框、多图层渐变、凹角或超出 `ClipChain` 容量时原子回滚并返回 `None`。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_build_element_affine_backdrop(
    element: &PaintElement,
    world_phys: [f32; 6],
    is_linear_fp16: bool,
    clip_phys: [f32; 4],
    ancestor_clips: &[ClipChainNode],
    clip_dedup_floor: usize,
    clip_arena: &mut ClipChainArena,
    palette: RenderPalette,
    pt: &PropertyTrees,
    item: &DisplayItem,
    affine_quads: &mut Vec<AffineQuadInstance>,
) -> Option<(std::ops::Range<usize>, [f32; 4])> {
    if pt.effects.get(item.effect_id).has_active_backdrop_filter() {
        return None;
    }
    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    // 旋转/斜切阴影交由 Tier-1 统一处理（保真 Spandrel / Filter 语义）。
    if style.shadow().is_some()
        || visuals
            .and_then(|v| v.box_shadows.as_deref())
            .is_some_and(|s| s.iter().any(|l| l.color.0[3] > 0))
    {
        return None;
    }

    let local_rect = KurboRect::new(
        f64::from(element.rect.x),
        f64::from(element.rect.y),
        f64::from(element.rect.right()),
        f64::from(element.rect.bottom()),
    );
    let LocalBoxInverse {
        inv_origin_dx,
        inv_dy_xy,
        screen_aabb,
        max_scale,
    } = build_local_box_inverse(world_phys, local_rect)?;
    let corners = CornerRadii::resolve(style, visuals, local_rect);
    let (rx, ry, cp) = tier0_local_radii_and_p(corners, max_scale)?;
    let border_widths = effective_border_widths(element.visual, style, visuals);

    // 校验边框：仅接收统一色实线边框（允许各边不等宽，着色器按 X/Y 独立扣减椭圆内角）。
    let has_any_border = border_widths.iter().any(|&w| w > 0.0);
    let mut border_rgba = [0_u8; 4];
    let mut eff_bw = [0.0_f32; 4];
    if has_any_border {
        let styles: [BorderStyleVal; 4] = visuals
            .and_then(|v| v.border_styles)
            .unwrap_or([BorderStyleVal::Solid; 4]);
        let colors: [[u8; 4]; 4] = match visuals.and_then(|v| v.border_colors) {
            Some(per_side) => [
                per_side[0].map_or(palette.border, resolve_color),
                per_side[1].map_or(palette.border, resolve_color),
                per_side[2].map_or(palette.border, resolve_color),
                per_side[3].map_or(palette.border, resolve_color),
            ],
            None => {
                let c = style.border_color().map_or(palette.border, resolve_color);
                [c; 4]
            }
        };
        let mut active_color: Option<[u8; 4]> = None;
        for side in 0..4 {
            if border_widths[side] <= 0.0 || styles[side].suppresses_border_width() {
                continue;
            }
            if !matches!(styles[side], BorderStyleVal::Solid | BorderStyleVal::Auto) {
                return None;
            }
            if let Some(prev) = active_color {
                if prev != colors[side] {
                    return None;
                }
            } else {
                active_color = Some(colors[side]);
            }
            eff_bw[side] = border_widths[side];
        }
        if let Some(c) = active_color
            && c[3] > 0
        {
            border_rgba = c;
        } else {
            eff_bw = [0.0; 4];
        }
    }
    if border_rgba[3] > 0 && eff_bw.iter().any(|&w| w > 0.0) {
        let (clamped, _crosses) = super::sdf_backdrop::check_solid_border_inner_clamp(
            local_rect.width() as f32,
            local_rect.height() as f32,
            rx,
            ry,
            corners,
            eff_bw,
        );
        // `sdf_quad_affine.wgsl` 用 `min(cov_inner, cov_outer)` 计算内盒覆盖率而不执行 `outer ∩ inner_rect`
        // 裁剪；凡叠角缩减压小任意内角半径（可能使 `inner` 凸出 `outer`），原子退回 Tier-1。
        if clamped {
            return None;
        }
    }

    let layers = visuals.and_then(|v| v.bg_layers.as_deref());
    let images = layers
        .and_then(|l| l.images.as_deref())
        .filter(|s| !s.is_empty());
    let clip_slice = layers
        .and_then(|l| l.clips.as_deref())
        .filter(|s| !s.is_empty());
    let fallback_clip = visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip);
    let bottom_idx = images.map_or(0, |imgs| imgs.len().saturating_sub(1));
    let bottom_clip = clip_slice
        .map(|s| s[bottom_idx % s.len()])
        .unwrap_or(fallback_clip);
    if !matches!(
        bottom_clip,
        BackgroundBoxVal::BorderBox | BackgroundBoxVal::PaddingBox | BackgroundBoxVal::ContentBox
    ) {
        return None;
    }
    if visuals.is_some_and(|v| v.bg_blend_mode != BlendModeVal::Normal)
        || layers
            .and_then(|l| l.blend_modes.as_deref())
            .is_some_and(|m| m.iter().any(|&b| b != BlendModeVal::Normal))
    {
        return None;
    }

    let aq_start = affine_quads.len();
    let cc_arena_start = clip_arena.len();
    let mut overall = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let bg_rgba = style.background().map(resolve_color).filter(|c| c[3] > 0);
    let has_visible_border = border_rgba[3] > 0 && eff_bw.iter().any(|&w| w > 0.0);

    let build_sub_box = |box_r: KurboRect,
                         box_c: CornerRadii,
                         clip_arena: &mut ClipChainArena|
     -> Option<SubBoxAffine> {
        let inv = build_local_box_inverse(world_phys, box_r)?;
        let (srx, sry, scp) = tier0_local_radii_and_p(box_c, inv.max_scale)?;
        if !affine_clip_chain_prunes_empty(
            ancestor_clips,
            world_phys,
            inv.screen_aabb,
            srx,
            sry,
            scp,
            clip_dedup_floor,
            clip_arena,
        ) {
            return None;
        }
        let shape_clip = [
            0,
            0,
            pack_corner_p_pair(scp[0], scp[1]),
            pack_corner_p_pair(scp[2], scp[3]),
        ];
        Some(SubBoxAffine {
            inv,
            radii_x: srx,
            radii_y: sry,
            shape_clip,
        })
    };

    if let Some(imgs) = images {
        if imgs.len() != 1 {
            return None;
        }
        let Some(grad) = try_build_affine_gradient_quad(
            &imgs[0],
            layers,
            visuals,
            local_rect,
            border_widths,
            element.padding,
            corners,
            world_phys,
            clip_phys,
            ancestor_clips,
            clip_dedup_floor,
            clip_arena,
        ) else {
            clip_arena.truncate(cc_arena_start);
            return None;
        };

        if let Some(bg) = bg_rgba {
            let (bg_r, bg_c, bg_clamped) = resolve_bg_box_checked(
                local_rect,
                border_widths,
                element.padding,
                corners,
                bottom_clip,
            );
            if bg_clamped && !corners.is_zero() {
                affine_quads.truncate(aq_start);
                clip_arena.truncate(cc_arena_start);
                return None;
            }
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let Some(sub) = build_sub_box(bg_r, bg_c, clip_arena) else {
                    affine_quads.truncate(aq_start);
                    clip_arena.truncate(cc_arena_start);
                    return None;
                };
                overall = union_rect4(overall, intersect_rect4(sub.inv.screen_aabb, clip_phys));
                affine_quads.push(AffineQuadInstance {
                    screen_aabb: sub.inv.screen_aabb,
                    local_size_mode: [bg_r.width() as f32, bg_r.height() as f32, 0.0, 0.0],
                    clip_rect: clip_phys,
                    inv_origin_dx: sub.inv.inv_origin_dx,
                    inv_dy_grad: [sub.inv.inv_dy_xy[0], sub.inv.inv_dy_xy[1], 0.0, 0.0],
                    radii_x: sub.radii_x,
                    radii_y: sub.radii_y,
                    border_widths: [0.0; 4],
                    bg_color: rgba_to_target_f32(bg, is_linear_fp16),
                    border_or_bg2: [0.0; 4],
                    shape_clip: sub.shape_clip,
                });
            }
        }
        overall = union_rect4(overall, intersect_rect4(grad.screen_aabb, clip_phys));
        affine_quads.push(grad);
        if has_visible_border {
            if !affine_clip_chain_prunes_empty(
                ancestor_clips,
                world_phys,
                screen_aabb,
                rx,
                ry,
                cp,
                clip_dedup_floor,
                clip_arena,
            ) {
                affine_quads.truncate(aq_start);
                clip_arena.truncate(cc_arena_start);
                return None;
            }
            overall = union_rect4(overall, intersect_rect4(screen_aabb, clip_phys));
            affine_quads.push(AffineQuadInstance {
                screen_aabb,
                local_size_mode: [
                    local_rect.width() as f32,
                    local_rect.height() as f32,
                    0.0,
                    0.0,
                ],
                clip_rect: clip_phys,
                inv_origin_dx,
                inv_dy_grad: [inv_dy_xy[0], inv_dy_xy[1], 0.0, 0.0],
                radii_x: rx,
                radii_y: ry,
                border_widths: eff_bw,
                bg_color: [0.0; 4],
                border_or_bg2: rgba_to_target_f32(border_rgba, is_linear_fp16),
                shape_clip: [
                    0,
                    0,
                    pack_corner_p_pair(cp[0], cp[1]),
                    pack_corner_p_pair(cp[2], cp[3]),
                ],
            });
        }
    } else if bg_rgba.is_some() || has_visible_border {
        if bottom_clip == BackgroundBoxVal::ContentBox
            && let Some(bg) = bg_rgba
        {
            let (bg_r, bg_c, bg_clamped) = resolve_bg_box_checked(
                local_rect,
                border_widths,
                element.padding,
                corners,
                BackgroundBoxVal::ContentBox,
            );
            if bg_clamped && !corners.is_zero() {
                affine_quads.truncate(aq_start);
                clip_arena.truncate(cc_arena_start);
                return None;
            }
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let Some(sub) = build_sub_box(bg_r, bg_c, clip_arena) else {
                    affine_quads.truncate(aq_start);
                    clip_arena.truncate(cc_arena_start);
                    return None;
                };
                overall = union_rect4(overall, intersect_rect4(sub.inv.screen_aabb, clip_phys));
                affine_quads.push(AffineQuadInstance {
                    screen_aabb: sub.inv.screen_aabb,
                    local_size_mode: [bg_r.width() as f32, bg_r.height() as f32, 0.0, 0.0],
                    clip_rect: clip_phys,
                    inv_origin_dx: sub.inv.inv_origin_dx,
                    inv_dy_grad: [sub.inv.inv_dy_xy[0], sub.inv.inv_dy_xy[1], 0.0, 0.0],
                    radii_x: sub.radii_x,
                    radii_y: sub.radii_y,
                    border_widths: [0.0; 4],
                    bg_color: rgba_to_target_f32(bg, is_linear_fp16),
                    border_or_bg2: [0.0; 4],
                    shape_clip: sub.shape_clip,
                });
            }
            if has_visible_border {
                if !affine_clip_chain_prunes_empty(
                    ancestor_clips,
                    world_phys,
                    screen_aabb,
                    rx,
                    ry,
                    cp,
                    clip_dedup_floor,
                    clip_arena,
                ) {
                    affine_quads.truncate(aq_start);
                    clip_arena.truncate(cc_arena_start);
                    return None;
                }
                overall = union_rect4(overall, intersect_rect4(screen_aabb, clip_phys));
                affine_quads.push(AffineQuadInstance {
                    screen_aabb,
                    local_size_mode: [
                        local_rect.width() as f32,
                        local_rect.height() as f32,
                        0.0,
                        0.0,
                    ],
                    clip_rect: clip_phys,
                    inv_origin_dx,
                    inv_dy_grad: [inv_dy_xy[0], inv_dy_xy[1], 0.0, 0.0],
                    radii_x: rx,
                    radii_y: ry,
                    border_widths: eff_bw,
                    bg_color: [0.0; 4],
                    border_or_bg2: rgba_to_target_f32(border_rgba, is_linear_fp16),
                    shape_clip: [
                        0,
                        0,
                        pack_corner_p_pair(cp[0], cp[1]),
                        pack_corner_p_pair(cp[2], cp[3]),
                    ],
                });
            }
        } else {
            // `border-box` (mode 0) 或 `padding-box` (mode 1) 单次合批绘制背景 + 实线边框。
            if bottom_clip == BackgroundBoxVal::PaddingBox && !has_visible_border {
                let (pr, pc, p_clamped) = resolve_bg_box_checked(
                    local_rect,
                    border_widths,
                    element.padding,
                    corners,
                    BackgroundBoxVal::PaddingBox,
                );
                if p_clamped && !corners.is_zero() {
                    affine_quads.truncate(aq_start);
                    clip_arena.truncate(cc_arena_start);
                    return None;
                }
                if pr.width() > 0.0 && pr.height() > 0.0 {
                    let Some(sub) = build_sub_box(pr, pc, clip_arena) else {
                        affine_quads.truncate(aq_start);
                        clip_arena.truncate(cc_arena_start);
                        return None;
                    };
                    overall = union_rect4(overall, intersect_rect4(sub.inv.screen_aabb, clip_phys));
                    affine_quads.push(AffineQuadInstance {
                        screen_aabb: sub.inv.screen_aabb,
                        local_size_mode: [pr.width() as f32, pr.height() as f32, 0.0, 0.0],
                        clip_rect: clip_phys,
                        inv_origin_dx: sub.inv.inv_origin_dx,
                        inv_dy_grad: [sub.inv.inv_dy_xy[0], sub.inv.inv_dy_xy[1], 0.0, 0.0],
                        radii_x: sub.radii_x,
                        radii_y: sub.radii_y,
                        border_widths: [0.0; 4],
                        bg_color: bg_rgba
                            .map_or([0.0; 4], |c| rgba_to_target_f32(c, is_linear_fp16)),
                        border_or_bg2: [0.0; 4],
                        shape_clip: sub.shape_clip,
                    });
                }
            } else {
                if !affine_clip_chain_prunes_empty(
                    ancestor_clips,
                    world_phys,
                    screen_aabb,
                    rx,
                    ry,
                    cp,
                    clip_dedup_floor,
                    clip_arena,
                ) {
                    affine_quads.truncate(aq_start);
                    clip_arena.truncate(cc_arena_start);
                    return None;
                }
                let mode = if bottom_clip == BackgroundBoxVal::PaddingBox && has_visible_border {
                    1.0
                } else {
                    0.0
                };
                overall = union_rect4(overall, intersect_rect4(screen_aabb, clip_phys));
                affine_quads.push(AffineQuadInstance {
                    screen_aabb,
                    local_size_mode: [
                        local_rect.width() as f32,
                        local_rect.height() as f32,
                        mode,
                        0.0,
                    ],
                    clip_rect: clip_phys,
                    inv_origin_dx,
                    inv_dy_grad: [inv_dy_xy[0], inv_dy_xy[1], 0.0, 0.0],
                    radii_x: rx,
                    radii_y: ry,
                    border_widths: eff_bw,
                    bg_color: bg_rgba.map_or([0.0; 4], |c| rgba_to_target_f32(c, is_linear_fp16)),
                    border_or_bg2: if has_visible_border {
                        rgba_to_target_f32(border_rgba, is_linear_fp16)
                    } else {
                        [0.0; 4]
                    },
                    shape_clip: [
                        0,
                        0,
                        pack_corner_p_pair(cp[0], cp[1]),
                        pack_corner_p_pair(cp[2], cp[3]),
                    ],
                });
            }
        }
    }

    if overall[2] <= overall[0] || overall[3] <= overall[1] {
        overall = [0.0; 4];
    }
    Some((aq_start..affine_quads.len(), overall))
}

#[allow(clippy::too_many_arguments)]
fn try_build_affine_gradient_quad(
    image: &BackgroundImageLayer,
    layers: Option<&zenui_style::cascade::BackgroundLayers>,
    visuals: Option<&crate::scene::PaintVisuals>,
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    world_phys: [f32; 6],
    clip_phys: [f32; 4],
    ancestor_clips: &[ClipChainNode],
    clip_dedup_floor: usize,
    clip_arena: &mut ClipChainArena,
) -> Option<AffineQuadInstance> {
    let BackgroundImageLayer::LinearGradient {
        repeating: false,
        direction,
        interpolation,
        stops,
    } = image
    else {
        return None;
    };
    if !matches!(
        interpolation.color_space,
        GradientColorSpace::Default | GradientColorSpace::Srgb
    ) || stops.len() != 2
    {
        return None;
    }
    let (
        GradientStopItem::ColorStop {
            color: GradientStopColor::Srgb(c0),
            position: p0_opt,
        },
        GradientStopItem::ColorStop {
            color: GradientStopColor::Srgb(c1),
            position: p1_opt,
        },
    ) = (stops[0], stops[1])
    else {
        return None;
    };

    let origin_kind = layers
        .and_then(|l| l.origins.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| visuals.map_or(BackgroundBoxVal::PaddingBox, |v| v.bg_origin));
    let clip_kind = layers
        .and_then(|l| l.clips.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip));
    if !matches!(
        clip_kind,
        BackgroundBoxVal::BorderBox | BackgroundBoxVal::PaddingBox | BackgroundBoxVal::ContentBox
    ) {
        return None;
    }
    let size_spec = layers
        .and_then(|l| l.sizes.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_default();
    if !matches!(
        size_spec,
        BackgroundSizeLayer::Cover
            | BackgroundSizeLayer::Contain
            | BackgroundSizeLayer::Explicit(
                LengthPercentageOrAuto::Auto,
                LengthPercentageOrAuto::Auto
            )
    ) {
        return None;
    }
    let pos_x = layers
        .and_then(|l| l.positions_x.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
                v.bg_pos_x
            })
        });
    let pos_y = layers
        .and_then(|l| l.positions_y.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
                v.bg_pos_y
            })
        });
    if pos_x.resolve_px_f64(0.0).abs() > 1e-6 || pos_y.resolve_px_f64(0.0).abs() > 1e-6 {
        return None;
    }
    let repeat = layers
        .and_then(|l| l.repeats.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            BackgroundRepeatLayer::from_scalar(
                visuals.map_or(zenui_style::cascade::BackgroundRepeatVal::Repeat, |v| {
                    v.bg_repeat
                }),
            )
        });
    if matches!(
        repeat.x,
        BackgroundRepeatAxis::Space | BackgroundRepeatAxis::Round
    ) || matches!(
        repeat.y,
        BackgroundRepeatAxis::Space | BackgroundRepeatAxis::Round
    ) {
        return None;
    }

    let (origin_rect, _) = resolve_bg_box(
        border_rect,
        border_widths,
        padding_widths,
        corners,
        origin_kind,
    );
    let (clip_box, clip_corners, clip_clamped) = resolve_bg_box_checked(
        border_rect,
        border_widths,
        padding_widths,
        corners,
        clip_kind,
    );
    if clip_clamped && !corners.is_zero() {
        return None;
    }
    if (origin_rect.x0 - clip_box.x0).abs() > 1e-4
        || (origin_rect.y0 - clip_box.y0).abs() > 1e-4
        || (origin_rect.x1 - clip_box.x1).abs() > 1e-4
        || (origin_rect.y1 - clip_box.y1).abs() > 1e-4
    {
        return None;
    }
    let w = origin_rect.width();
    let h = origin_rect.height();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (dx_dir, dy_dir) = resolve_linear_dir_local(*direction, w, h);
    let axis_len = w * dx_dir.abs() + h * dy_dir.abs();
    if !axis_len.is_finite() || axis_len <= 1e-4 {
        return None;
    }
    let t0 = match p0_opt {
        None => 0.0,
        Some(GradientStopPos::Length(lp)) => lp.resolve_px_f64(axis_len),
        _ => return None,
    };
    let t1 = match p1_opt {
        None => axis_len,
        Some(GradientStopPos::Length(lp)) => lp.resolve_px_f64(axis_len),
        _ => return None,
    };
    if !t0.is_finite() || !t1.is_finite() || (t1 - t0) <= 1.0 {
        return None;
    }

    let LocalBoxInverse {
        inv_origin_dx,
        inv_dy_xy,
        screen_aabb,
        max_scale,
    } = build_local_box_inverse(world_phys, clip_box)?;
    let (rx, ry, cp) = tier0_local_radii_and_p(clip_corners, max_scale)?;
    if !affine_clip_chain_prunes_empty(
        ancestor_clips,
        world_phys,
        screen_aabb,
        rx,
        ry,
        cp,
        clip_dedup_floor,
        clip_arena,
    ) {
        return None;
    }

    // 在局部 `[0, W] × [0, H]` 空间求 `t(p_loc) = g_loc · p_loc - s0_loc`，再拉回物理屏幕空间：
    // `t(x, y) = x * (g_loc · inv_dx) + y * (g_loc · inv_dy) - (s0_loc - g_loc · inv_t)`，
    // 严格兼容旋转、斜切、镜像与非等比缩放。
    let inv_span = 1.0 / (t1 - t0);
    let glx = dx_dir * inv_span;
    let gly = dy_dir * inv_span;
    let p0x = 0.5 * w - dx_dir * (0.5 * axis_len - t0);
    let p0y = 0.5 * h - dy_dir * (0.5 * axis_len - t0);
    let s0_loc = p0x * glx + p0y * gly;
    let gx_phys = glx * f64::from(inv_origin_dx[2]) + gly * f64::from(inv_origin_dx[3]);
    let gy_phys = glx * f64::from(inv_dy_xy[0]) + gly * f64::from(inv_dy_xy[1]);
    let s0_phys = s0_loc - (glx * f64::from(inv_origin_dx[0]) + gly * f64::from(inv_origin_dx[1]));

    // Mode 2.0 保持原始 sRGB 端点颜色，由着色器先做预乘 sRGB 插值再按目标轨解码线性。
    let to_srgb_f32 = |rgba: [u8; 4]| {
        [
            f32::from(rgba[0]) / 255.0,
            f32::from(rgba[1]) / 255.0,
            f32::from(rgba[2]) / 255.0,
            f32::from(rgba[3]) / 255.0,
        ]
    };

    Some(AffineQuadInstance {
        screen_aabb,
        local_size_mode: [w as f32, h as f32, 2.0, s0_phys as f32],
        clip_rect: clip_phys,
        inv_origin_dx,
        inv_dy_grad: [inv_dy_xy[0], inv_dy_xy[1], gx_phys as f32, gy_phys as f32],
        radii_x: rx,
        radii_y: ry,
        border_widths: [0.0; 4],
        bg_color: to_srgb_f32(c0.0),
        border_or_bg2: to_srgb_f32(c1.0),
        shape_clip: [
            0,
            0,
            pack_corner_p_pair(cp[0], cp[1]),
            pack_corner_p_pair(cp[2], cp[3]),
        ],
    })
}

fn resolve_linear_dir_local(direction: LinearGradientDirection, w: f64, h: f64) -> (f64, f64) {
    let norm = |x: f64, y: f64| {
        let l = x.hypot(y);
        if l > 0.0 { (x / l, y / l) } else { (0.0, 1.0) }
    };
    match direction {
        LinearGradientDirection::Angle(deg) => {
            let d = deg.to_f64_deg().rem_euclid(360.0);
            if d == 0.0 {
                (0.0, -1.0)
            } else if d == 90.0 {
                (1.0, 0.0)
            } else if d == 180.0 {
                (0.0, 1.0)
            } else if d == 270.0 {
                (-1.0, 0.0)
            } else {
                let rad = d.to_radians();
                (rad.sin(), -rad.cos())
            }
        }
        LinearGradientDirection::ToTop => (0.0, -1.0),
        LinearGradientDirection::ToBottom => (0.0, 1.0),
        LinearGradientDirection::ToLeft => (-1.0, 0.0),
        LinearGradientDirection::ToRight => (1.0, 0.0),
        LinearGradientDirection::ToTopRight => norm(h, -w),
        LinearGradientDirection::ToTopLeft => norm(-h, -w),
        LinearGradientDirection::ToBottomRight => norm(h, w),
        LinearGradientDirection::ToBottomLeft => norm(-h, w),
    }
}

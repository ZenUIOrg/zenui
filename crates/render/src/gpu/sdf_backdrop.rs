//! 元素背景/圆角/边框/2-stop sRGB 线性渐变与 Spandrel 卷积分解内外阴影的原生 GPU SDF 降级构建器。

use std::ops::Range;

use vello_common::kurbo::Rect as KurboRect;
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, BlendModeVal, BorderStyleVal, FixedPercent, GradientColorSpace,
    GradientStopColor, GradientStopItem, GradientStopPos, LengthPercentage, LengthPercentageOrAuto,
    LinearGradientDirection,
};

use crate::paint::superellipse::{
    corner_inset_radius_factor, pack_corner_p_pair, unpack_corner_p_pair,
};
use crate::paint::{CornerRadii, effective_border_widths, resolve_bg_box, resolve_bg_box_checked};
use crate::scene::{DisplayItem, PaintElement, PropertyTrees};

use super::clip_chain::{
    ClipChainArena, ClipChainNode, build_pruned_clip_chain, tier0_phys_radii_and_p,
};
use super::sdf_pipeline::{QuadInstance, ShadowInstance, ShadowKind};
use super::sdf_planner::{circular_phys_radii, intersect_rect4, rgba_to_f32, union_rect4};
use super::{RenderPalette, resolve_color};

/// 单个有序背景阶段原语索引（严格按 CSS 顺序：外阴影 -> 背景/渐变 -> `inset` 内阴影 -> 边框）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BackdropPrim {
    Quad(usize),
    AffineQuad(usize),
    Shadow(usize),
}

/// 校验实线边框内盒椭圆/超椭圆半径是否触发叠角缩减，返回 `(inner_radii_clamped, crosses_inner)`。
pub(super) fn check_solid_border_inner_clamp(
    w: f32,
    h: f32,
    rx: [f32; 4],
    ry: [f32; 4],
    corners: CornerRadii,
    bw: [f32; 4],
) -> (bool, bool) {
    let iw = (w - bw[1] - bw[3]).max(0.0);
    let ih = (h - bw[0] - bw[2]).max(0.0);
    if iw <= 0.0 || ih <= 0.0 {
        return (false, false);
    }
    let shapes = corners.shapes.to_array();
    let fac = shapes.map(|s| corner_inset_radius_factor(s) as f32);
    let bwx = [bw[3], bw[1], bw[1], bw[3]];
    let bwy = [bw[0], bw[0], bw[2], bw[2]];
    let mut irx = [0.0_f32; 4];
    let mut iry = [0.0_f32; 4];
    for i in 0..4 {
        let x = (rx[i] - bwx[i] * fac[i]).max(0.0);
        let y = (ry[i] - bwy[i] * fac[i]).max(0.0);
        if x > 1e-6 && y > 1e-6 {
            irx[i] = x;
            iry[i] = y;
        }
    }
    let s_top = irx[0] + irx[1];
    let s_bot = irx[3] + irx[2];
    let s_lft = iry[0] + iry[3];
    let s_rgt = iry[1] + iry[2];
    let f = [
        if s_top > 0.0 { iw / s_top } else { 1.0 },
        if s_bot > 0.0 { iw / s_bot } else { 1.0 },
        if s_lft > 0.0 { ih / s_lft } else { 1.0 },
        if s_rgt > 0.0 { ih / s_rgt } else { 1.0 },
    ]
    .into_iter()
    .fold(1.0_f32, f32::min)
    .clamp(0.0, 1.0);
    if f < 1.0 - 1e-6 {
        let crosses = (0..4).any(|i| irx[i] > 1e-6 && (bwx[i] > 0.0 || bwy[i] > 0.0));
        (true, crosses)
    } else {
        (false, false)
    }
}

/// 虚线边框与虚线外轮廓共享的单一真源准入校验（严格匹配 `sdf_quad_dashed.wgsl` 前置条件）：
/// - 各向同性缩放、非亚像素周期（`5w >= 1.5`）、对边条带严格互不相交（`ow, oh >= 2w`）；
/// - 椭圆与凸超椭圆 `p ∈ {0.0} ∪ [1.0, 8.0]`，单角最大半径 `<= 4096 px`（零 `f32` 相消与 `KAPPA` 偏差）；
/// - 每个非零曲线角均满足内半径严格大于零（无 `0 < R <= w*f(p)` 微角且内宽高比 `<= 100:1`）、
///   内盒未触发叠角夹紧、对角内曲线间距 `>= 2 px` 且总周长不超过 `MAX_BORDER_DASHES` 预算。
#[cfg(feature = "dashed-borders")]
pub(super) fn can_lower_sdf_dashed_ring(
    bounds: [f32; 4],
    phys_rx: [f32; 4],
    phys_ry: [f32; 4],
    phys_p: [f32; 4],
    w0: f32,
    uniform_scale: bool,
) -> bool {
    if !uniform_scale || !w0.is_finite() || w0 * 5.0 < 1.5 {
        return false;
    }
    let ow = bounds[2] - bounds[0];
    let oh = bounds[3] - bounds[1];
    // 盒边长上限 `65536 px` 保证 `f32` 周长相位 ULP `<= 0.03125 px`，超巨盒直通 Tier-1A `f64` 视口裁剪路径。
    if !ow.is_finite()
        || !oh.is_finite()
        || ow < 2.0 * w0
        || oh < 2.0 * w0
        || ow > 65_536.0
        || oh > 65_536.0
    {
        return false;
    }
    let iw = (ow - 2.0 * w0).max(0.0);
    let ih = (oh - 2.0 * w0).max(0.0);
    let mut irx = [0.0_f32; 4];
    let mut iry = [0.0_f32; 4];
    let mut sharp_cnt = 0u8;
    let mut curved_cnt = 0u8;
    for i in 0..4 {
        let rx = phys_rx[i];
        let ry = phys_ry[i];
        let p = phys_p[i];
        if !rx.is_finite() || !ry.is_finite() || !p.is_finite() || rx > 4096.0 || ry > 4096.0 {
            return false;
        }
        if (rx <= 1e-6 && ry <= 1e-6) || p <= 0.5 {
            sharp_cnt += 1;
            continue;
        }
        if !(1.0 - 1e-4..=8.0 + 1e-4).contains(&p) {
            return false;
        }
        let f = if (p - 2.0).abs() < 1e-4 {
            1.0_f32
        } else {
            let h = 1.0 - 2.0_f32.powf(-1.0 / p);
            if h <= 1e-6 {
                0.0
            } else {
                ((1.0 - std::f32::consts::FRAC_1_SQRT_2) / h).clamp(0.0, 1.0)
            }
        };
        let x_in = rx - w0 * f;
        let y_in = ry - w0 * f;
        if x_in < -1e-4 || y_in < -1e-4 {
            return false;
        }
        if x_in < 1e-3 || y_in < 1e-3 {
            // 仅接纳 `R == w * f(p)`（双轴同步落于零内半径边界点，如 `r == w` 正圆），
            // 其余偏心退化微角（一轴 > 0 另一轴 == 0）交由 Tier-1A 精确切分。
            if x_in.max(y_in) > 1e-3 {
                return false;
            }
            curved_cnt += 1;
            continue;
        }
        if x_in.max(y_in) > 100.0 * x_in.min(y_in) {
            return false;
        }
        irx[i] = x_in;
        iry[i] = y_in;
        curved_cnt += 1;
    }
    // 退化内孔（`ow == 2w` 或 `oh == 2w`）仅当四角全尖角或全曲线角时与 Tier-1A 同构，
    // 混排尖角+曲线角交由 Tier-1A（`HSeg`/`VSeg`/`Point` 态），杜绝尖角斜切与 Steiner 弧长分叉。
    if (iw <= 1e-4 || ih <= 1e-4) && sharp_cnt != 4 && curved_cnt != 4 {
        return false;
    }
    if irx[0] + irx[1] > iw + 1e-5
        || irx[3] + irx[2] > iw + 1e-5
        || iry[0] + iry[3] > ih + 1e-5
        || iry[1] + iry[2] > ih + 1e-5
    {
        return false;
    }
    for (a, b) in [(0usize, 2usize), (1, 3)] {
        if irx[a] > 0.0
            && irx[b] > 0.0
            && irx[a] + irx[b] > iw + 1e-4
            && iry[a] + iry[b] > ih + 1e-4
        {
            let ha = 1.0 - 2.0_f32.powf(-1.0 / phys_p[a]);
            let hb = 1.0 - 2.0_f32.powf(-1.0 / phys_p[b]);
            if ha * irx[a] + hb * irx[b] > iw - 2.0 && ha * iry[a] + hb * iry[b] > ih - 2.0 {
                return false;
            }
        }
    }
    // 周长保守上界检验（直边 + 曲线角 Manhattan 上界 + Steiner 法向转角），杜绝超预算展开。
    let mut perim_ub = 2.0 * (iw + ih);
    for i in 0..4 {
        if irx[i] > 0.0 {
            perim_ub += (irx[i] + iry[i]) + std::f32::consts::FRAC_PI_4 * w0;
        } else {
            perim_ub += w0;
        }
    }
    perim_ub.is_finite() && perim_ub <= 4096.0 * 5.0 * w0
}

/// 尝试将元素的背景/椭圆及凸超椭圆圆角/边框/内外阴影降级为原生 GPU SDF 原语序列并追加至复用暂存缓冲；
/// 不支持的特性或超出 `ClipChain` 容量时返回 `None` 并无损回滚全部暂存槽位，交由 Tier-1 处理。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_build_element_sdf_backdrop(
    element: &PaintElement,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
    ancestor_clips: &[ClipChainNode],
    clip_dedup_floor: usize,
    clip_arena: &mut ClipChainArena,
    palette: RenderPalette,
    pt: &PropertyTrees,
    item: &DisplayItem,
    shadows_arena: &mut Vec<ShadowInstance>,
    quads_arena: &mut Vec<QuadInstance>,
    prims_arena: &mut Vec<BackdropPrim>,
) -> Option<(Range<usize>, [f32; 4])> {
    let shadow_start = shadows_arena.len();
    let quad_start = quads_arena.len();
    let prim_start = prims_arena.len();
    let cc_start = clip_arena.len();
    let Some(overall_bounds) = try_build_element_sdf_backdrop_inner(
        element,
        sx,
        sy,
        tx,
        ty,
        clip_phys,
        palette,
        pt,
        item,
        shadows_arena,
        quads_arena,
        prims_arena,
    ) else {
        shadows_arena.truncate(shadow_start);
        quads_arena.truncate(quad_start);
        prims_arena.truncate(prim_start);
        clip_arena.truncate(cc_start);
        return None;
    };
    if !ancestor_clips.is_empty() {
        for q in &mut quads_arena[quad_start..] {
            let (p0, p1) = unpack_corner_p_pair(q.shape_clip[2]);
            let (p2, p3) = unpack_corner_p_pair(q.shape_clip[3]);
            let Some(cc_ref) = build_pruned_clip_chain(
                ancestor_clips,
                q.bounds,
                q.radii,
                q.radii_y,
                [p0, p1, p2, p3],
                clip_dedup_floor,
                clip_arena,
            ) else {
                shadows_arena.truncate(shadow_start);
                quads_arena.truncate(quad_start);
                prims_arena.truncate(prim_start);
                clip_arena.truncate(cc_start);
                return None;
            };
            // 虚线边框的段长求积不与圆角 `ClipChain` 做逐像素集合交，存在未剪枝祖先圆角时退回 Tier-1。
            if q.extra[0] > 2.5 && cc_ref.count > 0 {
                shadows_arena.truncate(shadow_start);
                quads_arena.truncate(quad_start);
                prims_arena.truncate(prim_start);
                clip_arena.truncate(cc_start);
                return None;
            }
            q.shape_clip[0] = cc_ref.start;
            q.shape_clip[1] = cc_ref.count;
        }
        for s in &mut shadows_arena[shadow_start..] {
            let (check_bounds, check_radii) = if s.is_inset {
                if s.kind == ShadowKind::Blur {
                    (s.cutout_bounds, s.cutout_radii)
                } else {
                    (s.shadow_bounds, s.shadow_radii)
                }
            } else if s.kind == ShadowKind::Blur {
                let pad = s.params[1];
                (
                    [
                        s.shadow_bounds[0] - pad,
                        s.shadow_bounds[1] - pad,
                        s.shadow_bounds[2] + pad,
                        s.shadow_bounds[3] + pad,
                    ],
                    [0.0; 4],
                )
            } else {
                (s.shadow_bounds, s.shadow_radii)
            };
            let check_p = check_radii.map(|r| if r > 1e-6 { 2.0_f32 } else { 0.0_f32 });
            let Some(cc_ref) = build_pruned_clip_chain(
                ancestor_clips,
                check_bounds,
                check_radii,
                check_radii,
                check_p,
                clip_dedup_floor,
                clip_arena,
            ) else {
                shadows_arena.truncate(shadow_start);
                quads_arena.truncate(quad_start);
                prims_arena.truncate(prim_start);
                clip_arena.truncate(cc_start);
                return None;
            };
            s.clip_chain = [cc_ref.start, cc_ref.count, 0, 0];
        }
    }
    Some((prim_start..prims_arena.len(), overall_bounds))
}

#[allow(clippy::too_many_arguments)]
fn try_build_element_sdf_backdrop_inner(
    element: &PaintElement,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
    palette: RenderPalette,
    pt: &PropertyTrees,
    item: &DisplayItem,
    shadows: &mut Vec<ShadowInstance>,
    quads: &mut Vec<QuadInstance>,
    prims: &mut Vec<BackdropPrim>,
) -> Option<[f32; 4]> {
    // 带 `backdrop-filter` 的元素回退到 Vello 路径。
    if pt.effects.get(item.effect_id).has_active_backdrop_filter() {
        return None;
    }

    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    let local_rect = KurboRect::new(
        f64::from(element.rect.x),
        f64::from(element.rect.y),
        f64::from(element.rect.right()),
        f64::from(element.rect.bottom()),
    );
    let corners = CornerRadii::resolve(style, visuals, local_rect);
    let (phys_rx, phys_ry, phys_p) = tier0_phys_radii_and_p(corners, sx, sy)?;
    let border_shape_clip = [
        0,
        0,
        pack_corner_p_pair(phys_p[0], phys_p[1]),
        pack_corner_p_pair(phys_p[2], phys_p[3]),
    ];
    let border_widths = effective_border_widths(element.visual, style, visuals);

    let bx0 = element.rect.x * sx + tx;
    let by0 = element.rect.y * sy + ty;
    let bx1 = element.rect.right() * sx + tx;
    let by1 = element.rect.bottom() * sy + ty;
    let border_bounds = [bx0, by0, bx1, by1];

    // 1. 解析外阴影（支持四角独立圆形 `round` 圆角与 Spandrel 3D LUT / GL10；椭圆、非 `round` 或非等比缩放模糊阴影回退）。
    let mut overall_bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let uniform_scale = (sx - sy).abs() < 1e-4;
    let mut has_inset_shadows = false;

    if let Some(layers) = visuals.and_then(|v| v.box_shadows.as_deref()) {
        for layer in layers.iter().rev() {
            if layer.inset {
                if layer.color.0[3] > 0
                    && (layer.offset_x.to_f32_px() != 0.0
                        || layer.offset_y.to_f32_px() != 0.0
                        || layer.spread_radius.to_f32_px() != 0.0
                        || layer.blur_radius.to_f32_px() > 0.0)
                {
                    has_inset_shadows = true;
                }
                continue;
            }
            let ox = f64::from(layer.offset_x.to_f32_px());
            let oy = f64::from(layer.offset_y.to_f32_px());
            let blur = layer.blur_radius.to_f32_px().max(0.0);
            let spread = f64::from(layer.spread_radius.to_f32_px());
            let rgba = layer.color.0;
            if rgba[3] == 0 || (ox == 0.0 && oy == 0.0 && spread == 0.0 && blur == 0.0) {
                continue;
            }
            let circ_radii = circular_phys_radii(corners, sx, sy)?;
            push_outer_shadow_instance(
                local_rect,
                corners,
                border_bounds,
                circ_radii,
                ox,
                oy,
                blur,
                spread,
                rgba,
                sx,
                sy,
                tx,
                ty,
                uniform_scale,
                clip_phys,
                shadows,
                prims,
                &mut overall_bounds,
            )?;
        }
    } else if let Some(sh) = style.shadow()
        && sh.color()[3] > 0
        && (sh.offset_x() != 0.0 || sh.offset_y() != 0.0 || sh.spread() != 0.0 || sh.blur() > 0.0)
    {
        let circ_radii = circular_phys_radii(corners, sx, sy)?;
        push_outer_shadow_instance(
            local_rect,
            corners,
            border_bounds,
            circ_radii,
            f64::from(sh.offset_x()),
            f64::from(sh.offset_y()),
            sh.blur().max(0.0),
            f64::from(sh.spread()),
            sh.color(),
            sx,
            sy,
            tx,
            ty,
            uniform_scale,
            clip_phys,
            shadows,
            prims,
            &mut overall_bounds,
        )?;
    }

    // 2. 校验并提取边框参数：
    //    - 实线边框（`Solid | Auto`）：统一色，每个非零圆角处相邻水平/垂直边宽相等（允许
    //      `CardHeader.border-b`、`CardFooter.border-t`、`ButtonGroup` 单边/三边圆角边框）；
    //    - 虚线边框（`Dashed`）：四边等宽同色、各向同性缩放、非亚像素周期且中线盒非退化。
    let has_any_border = border_widths.iter().any(|&w| w > 0.0);
    let mut border_rgba = [0_u8; 4];
    let mut phys_bw = [0.0_f32; 4];
    #[cfg(feature = "dashed-borders")]
    let mut border_is_dashed = false;
    #[cfg(not(feature = "dashed-borders"))]
    let border_is_dashed = false;
    let mut inner_radii_clamped = false;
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
        let mut saw_solid = false;
        let mut saw_dashed = false;
        #[cfg(feature = "dashed-borders")]
        let mut active_count = 0_u8;
        for side in 0..4 {
            if border_widths[side] <= 0.0 || styles[side].suppresses_border_width() {
                continue;
            }
            #[cfg(feature = "dashed-borders")]
            {
                active_count += 1;
            }
            match styles[side] {
                BorderStyleVal::Solid | BorderStyleVal::Auto => saw_solid = true,
                BorderStyleVal::Dashed => saw_dashed = true,
                _ => return None,
            }
            if let Some(prev) = active_color {
                if prev != colors[side] {
                    return None;
                }
            } else {
                active_color = Some(colors[side]);
            }
        }
        if saw_solid && saw_dashed {
            return None;
        }
        if let Some(c) = active_color
            && c[3] > 0
        {
            phys_bw = [
                border_widths[0] * sy,
                border_widths[1] * sx,
                border_widths[2] * sy,
                border_widths[3] * sx,
            ];
            if saw_dashed {
                #[cfg(not(feature = "dashed-borders"))]
                return None;
                #[cfg(feature = "dashed-borders")]
                {
                    let w0 = phys_bw[0];
                    if active_count != 4
                        || (phys_bw[1] - w0).abs() > 1e-4
                        || (phys_bw[2] - w0).abs() > 1e-4
                        || (phys_bw[3] - w0).abs() > 1e-4
                        || !can_lower_sdf_dashed_ring(
                            border_bounds,
                            phys_rx,
                            phys_ry,
                            phys_p,
                            w0,
                            uniform_scale,
                        )
                    {
                        return None;
                    }
                    border_is_dashed = true;
                }
            } else {
                // `sdf_quad.wgsl` 支持椭圆与凸超椭圆四角以及相邻不等宽实线边框的独立 X/Y 内角扣减；
                // 仅当叠角缩减压小了带非零相邻边框宽度的内角半径（内外曲边真实交叉）时回退 Tier-1。
                let (clamped, crosses) = check_solid_border_inner_clamp(
                    border_bounds[2] - border_bounds[0],
                    border_bounds[3] - border_bounds[1],
                    phys_rx,
                    phys_ry,
                    corners,
                    phys_bw,
                );
                if clamped {
                    inner_radii_clamped = true;
                    if crosses {
                        return None;
                    }
                }
            }
            border_rgba = c;
        }
    }

    // 3. 解析背景底色与可选单层 2-stop sRGB 线性渐变。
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
    // 窄高非等宽圆角盒发生内圆角叠角缩减且 `background-clip: padding-box` 时回退 Vello，保持与 `resolve_bg_box` 完全一致。
    if inner_radii_clamped && bottom_clip == BackgroundBoxVal::PaddingBox {
        return None;
    }
    if visuals.is_some_and(|v| v.bg_blend_mode != BlendModeVal::Normal) {
        return None;
    }
    if layers
        .and_then(|l| l.blend_modes.as_deref())
        .is_some_and(|m| m.iter().any(|&b| b != BlendModeVal::Normal))
    {
        return None;
    }

    let bg_rgba = style.background().map(resolve_color).filter(|c| c[3] > 0);

    let emit_quad = |quads: &mut Vec<QuadInstance>,
                     prims: &mut Vec<BackdropPrim>,
                     overall: &mut [f32; 4],
                     q: QuadInstance| {
        *overall = union_rect4(*overall, intersect_rect4(q.bounds, clip_phys));
        let qi = quads.len();
        quads.push(q);
        prims.push(BackdropPrim::Quad(qi));
    };

    let mut deferred_border_quad: Option<QuadInstance> = None;

    if let Some(imgs) = images {
        if imgs.len() != 1 {
            return None;
        }
        let grad_quad = try_build_linear_gradient_quad(
            &imgs[0],
            layers,
            visuals,
            local_rect,
            border_widths,
            element.padding,
            corners,
            sx,
            sy,
            tx,
            ty,
            clip_phys,
        )?;

        if let Some(bg) = bg_rgba {
            let (bg_r, bg_c, bg_clamped) = resolve_bg_box_checked(
                local_rect,
                border_widths,
                element.padding,
                corners,
                bottom_clip,
            );
            if bg_clamped && !corners.is_zero() {
                return None;
            }
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let (bg_rx, bg_ry, bg_p) = tier0_phys_radii_and_p(bg_c, sx, sy)?;
                let b = [
                    (bg_r.x0 as f32) * sx + tx,
                    (bg_r.y0 as f32) * sy + ty,
                    (bg_r.x1 as f32) * sx + tx,
                    (bg_r.y1 as f32) * sy + ty,
                ];
                emit_quad(
                    quads,
                    prims,
                    &mut overall_bounds,
                    QuadInstance {
                        bounds: b,
                        clip_rect: clip_phys,
                        radii: bg_rx,
                        border_widths: [0.0; 4],
                        bg_color: rgba_to_f32(bg),
                        border_or_bg2: [0.0; 4],
                        extra: [0.0; 4],
                        radii_y: bg_ry,
                        shape_clip: [
                            0,
                            0,
                            pack_corner_p_pair(bg_p[0], bg_p[1]),
                            pack_corner_p_pair(bg_p[2], bg_p[3]),
                        ],
                    },
                );
            }
        }
        emit_quad(quads, prims, &mut overall_bounds, grad_quad);
        if border_rgba[3] > 0
            && border_bounds[2] > border_bounds[0]
            && border_bounds[3] > border_bounds[1]
        {
            deferred_border_quad = Some(QuadInstance {
                bounds: border_bounds,
                clip_rect: clip_phys,
                radii: phys_rx,
                border_widths: phys_bw,
                bg_color: [0.0; 4],
                border_or_bg2: rgba_to_f32(border_rgba),
                extra: [if border_is_dashed { 3.0 } else { 0.0 }, 0.0, 0.0, 0.0],
                radii_y: phys_ry,
                shape_clip: border_shape_clip,
            });
        }
    } else if has_inset_shadows
        || (bg_rgba.is_some() && bottom_clip == BackgroundBoxVal::ContentBox)
    {
        if let Some(bg) = bg_rgba {
            let (bg_r, bg_c, bg_clamped) = resolve_bg_box_checked(
                local_rect,
                border_widths,
                element.padding,
                corners,
                bottom_clip,
            );
            if bg_clamped && !corners.is_zero() {
                return None;
            }
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let (bg_rx, bg_ry, bg_p) = tier0_phys_radii_and_p(bg_c, sx, sy)?;
                let b = [
                    (bg_r.x0 as f32) * sx + tx,
                    (bg_r.y0 as f32) * sy + ty,
                    (bg_r.x1 as f32) * sx + tx,
                    (bg_r.y1 as f32) * sy + ty,
                ];
                emit_quad(
                    quads,
                    prims,
                    &mut overall_bounds,
                    QuadInstance {
                        bounds: b,
                        clip_rect: clip_phys,
                        radii: bg_rx,
                        border_widths: [0.0; 4],
                        bg_color: rgba_to_f32(bg),
                        border_or_bg2: [0.0; 4],
                        extra: [0.0; 4],
                        radii_y: bg_ry,
                        shape_clip: [
                            0,
                            0,
                            pack_corner_p_pair(bg_p[0], bg_p[1]),
                            pack_corner_p_pair(bg_p[2], bg_p[3]),
                        ],
                    },
                );
            }
        }
        if border_rgba[3] > 0
            && border_bounds[2] > border_bounds[0]
            && border_bounds[3] > border_bounds[1]
        {
            deferred_border_quad = Some(QuadInstance {
                bounds: border_bounds,
                clip_rect: clip_phys,
                radii: phys_rx,
                border_widths: phys_bw,
                bg_color: [0.0; 4],
                border_or_bg2: rgba_to_f32(border_rgba),
                extra: [if border_is_dashed { 3.0 } else { 0.0 }, 0.0, 0.0, 0.0],
                radii_y: phys_ry,
                shape_clip: border_shape_clip,
            });
        }
    } else if (bg_rgba.is_some() || border_rgba[3] > 0)
        && border_bounds[2] > border_bounds[0]
        && border_bounds[3] > border_bounds[1]
    {
        let mode = match (
            border_is_dashed,
            bottom_clip == BackgroundBoxVal::PaddingBox,
        ) {
            (false, false) => 0.0_f32,
            (false, true) => 1.0_f32,
            (true, false) => 3.0_f32,
            (true, true) => 4.0_f32,
        };
        if border_rgba[3] == 0 && bottom_clip == BackgroundBoxVal::PaddingBox {
            let (bg_r, bg_c, bg_clamped) = resolve_bg_box_checked(
                local_rect,
                border_widths,
                element.padding,
                corners,
                BackgroundBoxVal::PaddingBox,
            );
            if bg_clamped && !corners.is_zero() {
                return None;
            }
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let (bg_rx, bg_ry, bg_p) = tier0_phys_radii_and_p(bg_c, sx, sy)?;
                let b = [
                    (bg_r.x0 as f32) * sx + tx,
                    (bg_r.y0 as f32) * sy + ty,
                    (bg_r.x1 as f32) * sx + tx,
                    (bg_r.y1 as f32) * sy + ty,
                ];
                emit_quad(
                    quads,
                    prims,
                    &mut overall_bounds,
                    QuadInstance {
                        bounds: b,
                        clip_rect: clip_phys,
                        radii: bg_rx,
                        border_widths: [0.0; 4],
                        bg_color: rgba_to_f32(bg_rgba.expect("bg present")),
                        border_or_bg2: [0.0; 4],
                        extra: [0.0; 4],
                        radii_y: bg_ry,
                        shape_clip: [
                            0,
                            0,
                            pack_corner_p_pair(bg_p[0], bg_p[1]),
                            pack_corner_p_pair(bg_p[2], bg_p[3]),
                        ],
                    },
                );
            }
        } else {
            emit_quad(
                quads,
                prims,
                &mut overall_bounds,
                QuadInstance {
                    bounds: border_bounds,
                    clip_rect: clip_phys,
                    radii: phys_rx,
                    border_widths: if border_rgba[3] > 0 {
                        phys_bw
                    } else {
                        [0.0; 4]
                    },
                    bg_color: bg_rgba.map_or([0.0; 4], rgba_to_f32),
                    border_or_bg2: rgba_to_f32(border_rgba),
                    extra: [mode, 0.0, 0.0, 0.0],
                    radii_y: phys_ry,
                    shape_clip: border_shape_clip,
                },
            );
        }
    }

    // 4. `inset` 内阴影（位于背景之后、边框之前，严格裁剪至内边距盒；塌缩洞短路为实心 `padding_box`）。
    if has_inset_shadows && let Some(layers) = visuals.and_then(|v| v.box_shadows.as_deref()) {
        let pad_rect = KurboRect::new(
            local_rect.x0 + f64::from(border_widths[3]),
            local_rect.y0 + f64::from(border_widths[0]),
            local_rect.x1 - f64::from(border_widths[1]),
            local_rect.y1 - f64::from(border_widths[2]),
        );
        if pad_rect.width() > 0.0 && pad_rect.height() > 0.0 {
            let (pad_corners, pad_clamped) = corners.inset_clamped(
                f64::from(border_widths[0]),
                f64::from(border_widths[1]),
                f64::from(border_widths[2]),
                f64::from(border_widths[3]),
                pad_rect.width(),
                pad_rect.height(),
            );
            if pad_clamped && !corners.is_zero() {
                return None;
            }
            let pad_phys_radii = circular_phys_radii(pad_corners, sx, sy)?;
            let pad_bounds = [
                (pad_rect.x0 as f32) * sx + tx,
                (pad_rect.y0 as f32) * sy + ty,
                (pad_rect.x1 as f32) * sx + tx,
                (pad_rect.y1 as f32) * sy + ty,
            ];
            for layer in layers.iter().rev().filter(|l| l.inset) {
                let ox = f64::from(layer.offset_x.to_f32_px());
                let oy = f64::from(layer.offset_y.to_f32_px());
                let blur = layer.blur_radius.to_f32_px().max(0.0);
                let spread = f64::from(layer.spread_radius.to_f32_px());
                let rgba = layer.color.0;
                push_inset_shadow_instance(
                    pad_rect,
                    pad_corners,
                    pad_bounds,
                    pad_phys_radii,
                    ox,
                    oy,
                    blur,
                    spread,
                    rgba,
                    sx,
                    sy,
                    tx,
                    ty,
                    uniform_scale,
                    clip_phys,
                    shadows,
                    quads,
                    prims,
                    &mut overall_bounds,
                )?;
            }
        }
    }

    // 5. 延迟边框（位于全部 `inset` 内阴影之上，严格对齐 CSS 2.2 / Backgrounds 3）。
    if let Some(bq) = deferred_border_quad {
        emit_quad(quads, prims, &mut overall_bounds, bq);
    }

    if overall_bounds[2] <= overall_bounds[0] || overall_bounds[3] <= overall_bounds[1] {
        overall_bounds = [0.0; 4];
    }
    Some(overall_bounds)
}

#[allow(clippy::too_many_arguments)]
fn push_outer_shadow_instance(
    local_rect: KurboRect,
    corners: CornerRadii,
    border_bounds: [f32; 4],
    cutout_radii: [f32; 4],
    ox: f64,
    oy: f64,
    blur: f32,
    spread: f64,
    rgba: [u8; 4],
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    uniform_scale: bool,
    clip_phys: [f32; 4],
    shadows: &mut Vec<ShadowInstance>,
    prims: &mut Vec<BackdropPrim>,
    overall_bounds: &mut [f32; 4],
) -> Option<()> {
    if ox == 0.0 && oy == 0.0 && spread == 0.0 && blur == 0.0 {
        return Some(());
    }
    if rgba[3] == 0 {
        return Some(());
    }
    let shadow_rect = KurboRect::new(
        local_rect.x0 + ox - spread,
        local_rect.y0 + oy - spread,
        local_rect.x1 + ox + spread,
        local_rect.y1 + oy + spread,
    );
    if shadow_rect.width() <= 0.0 || shadow_rect.height() <= 0.0 {
        return Some(());
    }
    let shadow_corners = corners
        .adjust_for_shadow(spread)
        .clamp_overlap(shadow_rect.width(), shadow_rect.height());
    if blur > 0.0 && !uniform_scale {
        return None;
    }
    let phys_radii = circular_phys_radii(shadow_corners, sx, sy)?;
    let sigma_phys = (blur * 0.5) * sx;
    let pad_px = if sigma_phys > 0.0 {
        (sigma_phys * 3.5).ceil() + 2.0
    } else {
        1.0
    };
    let sb = [
        (shadow_rect.x0 as f32) * sx + tx,
        (shadow_rect.y0 as f32) * sy + ty,
        (shadow_rect.x1 as f32) * sx + tx,
        (shadow_rect.y1 as f32) * sy + ty,
    ];
    let padded = [
        sb[0] - pad_px,
        sb[1] - pad_px,
        sb[2] + pad_px,
        sb[3] + pad_px,
    ];
    let (kind, flags) = if sigma_phys > 1e-4 {
        (ShadowKind::Blur, 0.0_f32)
    } else if phys_radii.iter().all(|&r| r <= 1e-6) && cutout_radii.iter().all(|&r| r <= 1e-6) {
        (ShadowKind::Ring, 1.0_f32)
    } else if rounded_rect_contains(sb, phys_radii, border_bounds, cutout_radii)
        || rounded_rect_contains(border_bounds, cutout_radii, sb, phys_radii)
    {
        (ShadowKind::Ring, 0.0_f32)
    } else {
        (ShadowKind::SharpOffset, 0.0_f32)
    };
    *overall_bounds = union_rect4(*overall_bounds, intersect_rect4(padded, clip_phys));
    let si = shadows.len();
    shadows.push(ShadowInstance {
        kind,
        is_inset: false,
        shadow_bounds: sb,
        clip_rect: clip_phys,
        cutout_bounds: border_bounds,
        cutout_radii,
        color: rgba_to_f32(rgba),
        params: [sigma_phys, pad_px, flags, 0.0],
        shadow_radii: phys_radii,
        clip_chain: [0; 4],
    });
    prims.push(BackdropPrim::Shadow(si));
    Some(())
}

#[allow(clippy::too_many_arguments)]
fn push_inset_shadow_instance(
    pad_rect: KurboRect,
    pad_corners: CornerRadii,
    pad_bounds: [f32; 4],
    pad_phys_radii: [f32; 4],
    ox: f64,
    oy: f64,
    blur: f32,
    spread: f64,
    rgba: [u8; 4],
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    uniform_scale: bool,
    clip_phys: [f32; 4],
    shadows: &mut Vec<ShadowInstance>,
    quads: &mut Vec<QuadInstance>,
    prims: &mut Vec<BackdropPrim>,
    overall_bounds: &mut [f32; 4],
) -> Option<()> {
    if ox == 0.0 && oy == 0.0 && spread == 0.0 && blur == 0.0 {
        return Some(());
    }
    if rgba[3] == 0 {
        return Some(());
    }
    let hole_rect = KurboRect::new(
        pad_rect.x0 + ox + spread,
        pad_rect.y0 + oy + spread,
        pad_rect.x1 + ox - spread,
        pad_rect.y1 + oy - spread,
    );
    let pad_p = pad_phys_radii.map(|r| if r > 1e-6 { 2.0_f32 } else { 0.0_f32 });
    let pad_shape_clip = [
        0,
        0,
        pack_corner_p_pair(pad_p[0], pad_p[1]),
        pack_corner_p_pair(pad_p[2], pad_p[3]),
    ];
    let push_solid_pad = |quads: &mut Vec<QuadInstance>,
                          prims: &mut Vec<BackdropPrim>,
                          overall_bounds: &mut [f32; 4]| {
        *overall_bounds = union_rect4(*overall_bounds, intersect_rect4(pad_bounds, clip_phys));
        let qi = quads.len();
        quads.push(QuadInstance {
            bounds: pad_bounds,
            clip_rect: clip_phys,
            radii: pad_phys_radii,
            border_widths: [0.0; 4],
            bg_color: rgba_to_f32(rgba),
            border_or_bg2: [0.0; 4],
            extra: [0.0; 4],
            radii_y: pad_phys_radii,
            shape_clip: pad_shape_clip,
        });
        prims.push(BackdropPrim::Quad(qi));
    };

    // 塌缩 `inset` 孔直接短路为 `padding_box` 实色填充，零阴影求积开销。
    if hole_rect.width() <= 0.0 || hole_rect.height() <= 0.0 {
        push_solid_pad(quads, prims, overall_bounds);
        return Some(());
    }

    let hole_corners = pad_corners
        .adjust_for_shadow(-spread)
        .clamp_overlap(hole_rect.width(), hole_rect.height());
    if blur > 0.0 && !uniform_scale {
        return None;
    }
    let hole_phys_radii = circular_phys_radii(hole_corners, sx, sy)?;
    let hole_bounds = [
        (hole_rect.x0 as f32) * sx + tx,
        (hole_rect.y0 as f32) * sy + ty,
        (hole_rect.x1 as f32) * sx + tx,
        (hole_rect.y1 as f32) * sy + ty,
    ];
    let sigma_phys = (blur * 0.5) * sx;

    if sigma_phys > 1e-4 {
        let reach = sigma_phys * 3.5 + 2.0;
        if hole_bounds[2] <= pad_bounds[0] - reach
            || hole_bounds[0] >= pad_bounds[2] + reach
            || hole_bounds[3] <= pad_bounds[1] - reach
            || hole_bounds[1] >= pad_bounds[3] + reach
        {
            push_solid_pad(quads, prims, overall_bounds);
            return Some(());
        }
        *overall_bounds = union_rect4(*overall_bounds, intersect_rect4(pad_bounds, clip_phys));
        let si = shadows.len();
        shadows.push(ShadowInstance {
            kind: ShadowKind::Blur,
            is_inset: true,
            shadow_bounds: hole_bounds,
            clip_rect: clip_phys,
            cutout_bounds: pad_bounds,
            cutout_radii: pad_phys_radii,
            color: rgba_to_f32(rgba),
            params: [sigma_phys, 0.0, 1.0, 0.0],
            shadow_radii: hole_phys_radii,
            clip_chain: [0; 4],
        });
        prims.push(BackdropPrim::Shadow(si));
        return Some(());
    }

    // 锐利 `inset` 内阴影：`Area((pad_rect \ hole_rect) ∩ clip)` 直接复用 `Ring` / `SharpOffset`。
    if hole_bounds[2] <= pad_bounds[0]
        || hole_bounds[0] >= pad_bounds[2]
        || hole_bounds[3] <= pad_bounds[1]
        || hole_bounds[1] >= pad_bounds[3]
    {
        push_solid_pad(quads, prims, overall_bounds);
        return Some(());
    }
    let (kind, flags) = if pad_phys_radii.iter().all(|&r| r <= 1e-6)
        && hole_phys_radii.iter().all(|&r| r <= 1e-6)
    {
        (ShadowKind::Ring, 1.0_f32)
    } else if rounded_rect_contains(pad_bounds, pad_phys_radii, hole_bounds, hole_phys_radii)
        || rounded_rect_contains(hole_bounds, hole_phys_radii, pad_bounds, pad_phys_radii)
    {
        (ShadowKind::Ring, 0.0_f32)
    } else {
        (ShadowKind::SharpOffset, 0.0_f32)
    };
    *overall_bounds = union_rect4(*overall_bounds, intersect_rect4(pad_bounds, clip_phys));
    let si = shadows.len();
    shadows.push(ShadowInstance {
        kind,
        is_inset: true,
        shadow_bounds: pad_bounds,
        clip_rect: clip_phys,
        cutout_bounds: hole_bounds,
        cutout_radii: hole_phys_radii,
        color: rgba_to_f32(rgba),
        params: [0.0, 1.0, flags, 0.0],
        shadow_radii: pad_phys_radii,
        clip_chain: [0; 4],
    });
    prims.push(BackdropPrim::Shadow(si));
    Some(())
}

/// 严格充要判定两个轴对齐圆角矩形是否满足集合包含 `inner ⊆ outer`（f64 计算避免边界舍入放宽；
/// 任意 NaN/非有限值一律保守返回 `false`）。
pub(super) fn rounded_rect_contains(
    outer: [f32; 4],
    outer_r: [f32; 4],
    inner: [f32; 4],
    inner_r: [f32; 4],
) -> bool {
    let dl = f64::from(inner[0]) - f64::from(outer[0]);
    let dt = f64::from(inner[1]) - f64::from(outer[1]);
    let dr = f64::from(outer[2]) - f64::from(inner[2]);
    let db = f64::from(outer[3]) - f64::from(inner[3]);
    if !(dl.is_finite()
        && dt.is_finite()
        && dr.is_finite()
        && db.is_finite()
        && dl >= 0.0
        && dt >= 0.0
        && dr >= 0.0
        && db >= 0.0)
    {
        return false;
    }
    let corners = [
        (dl, dt, f64::from(inner_r[0]), f64::from(outer_r[0])),
        (dr, dt, f64::from(inner_r[1]), f64::from(outer_r[1])),
        (dr, db, f64::from(inner_r[2]), f64::from(outer_r[2])),
        (dl, db, f64::from(inner_r[3]), f64::from(outer_r[3])),
    ];
    for (dx, dy, ra, rb) in corners {
        if !(ra.is_finite() && rb.is_finite()) {
            return false;
        }
        if rb > ra {
            let diff = rb - ra;
            let qx = (diff - dx).max(0.0);
            let qy = (diff - dy).max(0.0);
            let lhs = qx * qx + qy * qy;
            let rhs = diff * diff;
            if !lhs.is_finite() || !rhs.is_finite() || lhs > rhs {
                return false;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn try_build_linear_gradient_quad(
    image: &BackgroundImageLayer,
    layers: Option<&zenui_style::cascade::BackgroundLayers>,
    visuals: Option<&crate::scene::PaintVisuals>,
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
) -> Option<QuadInstance> {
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
    ) {
        return None;
    }
    if stops.len() != 2 {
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
    let is_full_size = matches!(
        size_spec,
        BackgroundSizeLayer::Cover
            | BackgroundSizeLayer::Contain
            | BackgroundSizeLayer::Explicit(
                LengthPercentageOrAuto::Auto,
                LengthPercentageOrAuto::Auto
            )
    );
    if !is_full_size {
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
    // 满盒渐变的 `background-position` 参考基数恒为 `origin_size - tile_size == 0.0`：
    // 只有对 `0.0` 求值为 0（如 `0%`/`50%`/`100%`/`0px`）时才零偏移；`calc(50% - 50px)` 等含非零长度项回退 Vello。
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
    let (dx, dy) = resolve_linear_dir_local(*direction, w, h);
    let is_axis_aligned = dx == 0.0 || dy == 0.0;
    if !is_axis_aligned && (sx - sy).abs() > 1e-4 {
        return None;
    }

    let axis_len = w * dx.abs() + h * dy.abs();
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

    let cx = 0.5 * (origin_rect.x0 + origin_rect.x1);
    let cy = 0.5 * (origin_rect.y0 + origin_rect.y1);
    let start_x = cx - dx * 0.5 * axis_len;
    let start_y = cy - dy * 0.5 * axis_len;

    let p0x = (start_x + dx * t0) * f64::from(sx) + f64::from(tx);
    let p0y = (start_y + dy * t0) * f64::from(sy) + f64::from(ty);
    let p1x = (start_x + dx * t1) * f64::from(sx) + f64::from(tx);
    let p1y = (start_y + dy * t1) * f64::from(sy) + f64::from(ty);
    let vx = p1x - p0x;
    let vy = p1y - p0y;
    let len2 = vx * vx + vy * vy;
    if !len2.is_finite() || len2 <= 1.0 {
        return None;
    }
    let gx = vx / len2;
    let gy = vy / len2;
    let s0 = p0x * gx + p0y * gy;

    let (grad_rx, grad_ry, grad_p) = tier0_phys_radii_and_p(clip_corners, sx, sy)?;
    let bounds = [
        (clip_box.x0 as f32) * sx + tx,
        (clip_box.y0 as f32) * sy + ty,
        (clip_box.x1 as f32) * sx + tx,
        (clip_box.y1 as f32) * sy + ty,
    ];
    Some(QuadInstance {
        bounds,
        clip_rect: clip_phys,
        radii: grad_rx,
        border_widths: [0.0; 4],
        bg_color: rgba_to_f32(c0.0),
        border_or_bg2: rgba_to_f32(c1.0),
        extra: [2.0, gx as f32, gy as f32, s0 as f32],
        radii_y: grad_ry,
        shape_clip: [
            0,
            0,
            pack_corner_p_pair(grad_p[0], grad_p[1]),
            pack_corner_p_pair(grad_p[2], grad_p[3]),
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

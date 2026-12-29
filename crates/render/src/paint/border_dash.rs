//! 统一 `Dashed` 边框与 `outline` 的 `K > 1` 凸超椭圆单次 `Fill::NonZero` 合并渲染（归属 `paint::border`）。
//!
//! 几何根因与单路径不变量：
//! - 有限凸超椭圆（`K > 1`，即 `p = 2^K > 2`）拐角的精确法向环厚在对角线处外凸至 `w * 2^(1/2 - 1/p) > w`，
//!   而在两切点平滑收敛回精确宽度 `w`；恒宽描边 `kurbo::stroke` 无法同时兼顾角环满覆与零跨窄孔渗色。
//! - 本模块保持完整闭合中心线（Part A）以精确宽度 `w` 经 `kurbo::stroke_with` 展开入单条 `unified: BezPath`
//!   （完整保留全部 `Join::Miter` 锐角/叠角/斜切、椭圆过渡带、小数 DPI 连续性与超大盒 TL 首尾闭合），
//!   再为每个 `K > 1` 拐角的活跃虚线段追加两条代数保正顺时针（`+1` 环绕）无自交封闭带（Part B）：
//!   1. **外弧带 `O* -> M`**：`O*(u,v) = M(u,v) - (w/2)(u,v)` 与中心弧 `M` 按 `Cap::Butt` 法线精切；
//!   2. **受界内弧带 `M -> Q`**：仅在真实内圆角域 `lx >= w && ly >= w`（`x_tan > w && y_tan > w`）
//!      内按内孔最近中心线弧长映射 `s*(q)`（三角不等式保单调无交叉）构造每条活跃虚线的顺时针 Voronoi 封闭带，
//!      相邻虚线段逐比特共享 `M(s) <-> Q*(s)` 切边且在拐角处自动止于中轴线，
//!      杜绝跨窄孔/对角异形角渗色、跨高阶/椭圆垂直臂渗入对侧空隙以及内拐角截断。
//! - 最终仅调用**单次** `target.fill_path(&unified)`（`Fill::NonZero`），零离屏图层、零额外裁剪、
//!   半透明绝不双倍变暗、小数 DPI 零接缝裂缝。

use std::ops::Range;

use vello_common::kurbo::{
    BezPath, Cap, CubicBez, Join, ParamCurve, ParamCurveArclen, ParamCurveDeriv, Point,
    Rect as KurboRect, Stroke, StrokeCtx, StrokeOpts, Vec2, stroke_with,
};
use vello_common::peniko::Fill;

use super::super::shape::CornerRadii;
use super::super::superellipse;
use super::super::{PaintScale, PaintSink, color};
use super::{
    CenterPiece, MAX_BORDER_DASHES, clip_center_pieces_with_phase, monotonic_cubic_interval_1d,
    pieces_to_path,
};

/// 与 `kurbo::dash` 内部弧长精度（`1e-6`）对齐，保证角段起止弧长相位零漂移。
const DASH_ACCURACY: f64 = 1e-6;
/// 自适应内曲线折线细分的递归深度上限（兼顾大半径精度与极小顶点数）。
const MAX_INNER_SUBDIV_DEPTH: u8 = 8;

/// 判定统一 `Dashed` 边框的角 `k`（`0=TL, 1=TR, 2=BR, 3=BL`）是否需要 `K > 1` 凸超椭圆双带补全：
/// 仅对有限 `K > 1`（`p = 2^K > 2`）且中线存在非退化拐角弧的角返回 `true`；
/// `round`/`bevel`/`scoop`/`notch`/`square` 与 `K <= 1` 均返回 `false` 走零开销快路径。
pub(super) fn corner_needs_superellipse_supplement(
    outer_clamped: CornerRadii,
    mid_corners: CornerRadii,
    k: usize,
) -> bool {
    let shape = outer_clamped.shapes.to_array()[k];
    if shape.is_square() || shape.is_notch() {
        return false;
    }
    let k_val = shape.k_f64();
    if !k_val.is_finite() || k_val <= 1.0 + 1e-6 {
        return false;
    }
    let (mid_rx, mid_ry) = corner_pair(mid_corners, k);
    mid_rx > 0.0 && mid_ry > 0.0
}

#[inline]
fn corner_pair(c: CornerRadii, k: usize) -> (f64, f64) {
    match k {
        0 => c.tl,
        1 => c.tr,
        2 => c.br,
        _ => c.bl,
    }
}

#[inline]
fn to_local_corner(outer: KurboRect, k: usize, p: Point) -> (f64, f64) {
    match k {
        0 => (p.x - outer.x0, p.y - outer.y0),
        1 => (outer.x1 - p.x, p.y - outer.y0),
        2 => (outer.x1 - p.x, outer.y1 - p.y),
        _ => (p.x - outer.x0, outer.y1 - p.y),
    }
}

#[inline]
fn to_screen_corner(outer: KurboRect, k: usize, lx: f64, ly: f64) -> Point {
    match k {
        0 => Point::new(outer.x0 + lx, outer.y0 + ly),
        1 => Point::new(outer.x1 - lx, outer.y0 + ly),
        2 => Point::new(outer.x1 - lx, outer.y1 - ly),
        _ => Point::new(outer.x0 + lx, outer.y1 - ly),
    }
}

/// 构造统一 `Dashed` 边框（含至少一个 `K > 1` 拐角）的单次 `Fill::NonZero` 合并轮廓路径。
///
/// 返回 `Some(unified)` 表示可直接单次 `fill_path`；返回 `None` 时表示由调用方回退至
/// `fill_ring_duty`（`solid` 标志为 `true` 表示全实心 `duty = 1.0`，否则按 `duty` 降级）。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_uniform_dashed_superellipse_path(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_rect: KurboRect,
    mid_corners: CornerRadii,
    inner_corners: CornerRadii,
    pieces: &[CenterPiece],
    corner_ranges: &[Range<usize>; 4],
    needs_supplement: &[bool; 4],
    w: f64,
    dash_pattern: [f64; 2],
    dash_period: f64,
    cap: Cap,
    join: Join,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
) -> Result<BezPath, bool> {
    if pieces.is_empty() {
        return Ok(BezPath::new());
    }
    let piece_lens: Vec<f64> = pieces.iter().map(piece_dash_arclen).collect();
    let total_len: f64 = piece_lens.iter().sum();
    if !total_len.is_finite() {
        return Err(false);
    }
    if total_len <= 0.0 {
        return Ok(BezPath::new());
    }
    // 闭合总周长不大于首个实线段长时整环无空隙，直接实心填充避免 `kurbo::finish_closed` 窄环内折。
    if total_len <= dash_pattern[0] {
        return Err(true);
    }

    let max_total_len = (MAX_BORDER_DASHES as f64) * dash_period;
    let tol = (0.25 / paint_scale.max_scale().max(1.0)).clamp(1e-4, 0.25);
    let mut stroke_ctx = StrokeCtx::default();
    let mut unified = BezPath::new();

    let is_huge = total_len > max_total_len;
    if !is_huge {
        let mid_path = pieces_to_path(pieces, true);
        let style = Stroke::new(w)
            .with_caps(cap)
            .with_join(join)
            .with_dashes(0.0, dash_pattern);
        stroke_with(
            &mid_path,
            &style,
            &StrokeOpts::default(),
            tol,
            &mut stroke_ctx,
        );
        unified.extend(stroke_ctx.output().iter());
    } else {
        let clipped = clip_center_pieces_with_phase(
            pieces,
            visible_local_clip.map(|r| r.inflate(w * 2.0, w * 2.0)),
            dash_pattern[0],
            dash_period,
            true,
        );
        let vis_len: f64 = clipped.iter().map(|(_, _, len)| *len).sum();
        if !vis_len.is_finite() || vis_len > max_total_len {
            return Err(false);
        }
        if vis_len <= 0.0 {
            return Ok(BezPath::new());
        }
        for (sub_path, phase_opt, _) in &clipped {
            let style = match phase_opt {
                Some(phase) => Stroke::new(w)
                    .with_caps(cap)
                    .with_join(join)
                    .with_dashes(*phase, dash_pattern),
                None => Stroke::new(w).with_caps(cap).with_join(join),
            };
            stroke_with(
                sub_path,
                &style,
                &StrokeOpts::default(),
                tol,
                &mut stroke_ctx,
            );
            unified.extend(stroke_ctx.output().iter());
        }
    }

    let c_mid = mid_corners.clamp_overlap(mid_rect.width(), mid_rect.height());
    // 外/内补齐带沿外框/内孔各自外扩 `pad`（约 1.5 物理像素，受内孔半宽约束绝不跨孔），
    // 使外/内曲线边缘完全由 `ring_clip` 单次抗锯齿，杜绝同边重合导致的双重覆盖率相乘变淡。
    let pad = (1.5 / paint_scale.min_scale().max(1e-3)).min(w * 0.25);
    for k in 0..4 {
        if !needs_supplement[k] || corner_ranges[k].is_empty() {
            continue;
        }
        let start_s: f64 = piece_lens[..corner_ranges[k].start].iter().sum();
        append_corner_superellipse_supplements(
            &mut unified,
            outer_rect,
            outer_clamped,
            c_mid,
            inner_corners,
            &pieces[corner_ranges[k].clone()],
            k,
            start_s,
            w,
            pad,
            dash_pattern[0],
            dash_period,
            max_total_len,
            is_huge,
            visible_local_clip,
        );
    }

    Ok(unified)
}

/// 统一 `Dashed` 边框含 `K > 1` 拐角时的单次 `Fill::NonZero` 绘制入口。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_uniform_dashed_with_superellipse_corners<S: PaintSink>(
    target: &mut S,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_rect: KurboRect,
    mid_corners: CornerRadii,
    inner_corners: CornerRadii,
    pieces: &[CenterPiece],
    corner_ranges: &[Range<usize>; 4],
    needs_supplement: &[bool; 4],
    outer_path: &BezPath,
    ring_clip: &BezPath,
    needs_outer_clip: bool,
    w: f64,
    paint: [u8; 4],
    dash_pattern: [f64; 2],
    dash_period: f64,
    duty: f32,
    cap: Cap,
    join: Join,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
    fill_ring_duty: &impl Fn(&mut S, f32),
) {
    match build_uniform_dashed_superellipse_path(
        outer_rect,
        outer_clamped,
        mid_rect,
        mid_corners,
        inner_corners,
        pieces,
        corner_ranges,
        needs_supplement,
        w,
        dash_pattern,
        dash_period,
        cap,
        join,
        paint_scale,
        visible_local_clip,
    ) {
        Ok(unified) => {
            if unified.elements().is_empty() {
                return;
            }
            if needs_outer_clip {
                target.push_clip_path(outer_path);
            }
            target.set_fill_rule(Fill::EvenOdd);
            target.push_clip_path(ring_clip);
            target.set_fill_rule(Fill::NonZero);
            target.set_paint(color(paint));
            target.fill_path(&unified);
            target.pop_clip();
            if needs_outer_clip {
                target.pop_clip();
            }
        }
        Err(true) => fill_ring_duty(target, 1.0),
        Err(false) => fill_ring_duty(target, duty),
    }
}

#[inline]
fn piece_dash_arclen(piece: &CenterPiece) -> f64 {
    match *piece {
        CenterPiece::HLine { x0, x1, .. } => (x1 - x0).abs(),
        CenterPiece::VLine { y0, y1, .. } => (y1 - y0).abs(),
        CenterPiece::Arc { p0, c1, c2, p1 } => CubicBez::new(p0, c1, c2, p1).arclen(DASH_ACCURACY),
    }
}

#[allow(clippy::too_many_arguments)]
fn append_corner_superellipse_supplements(
    unified: &mut BezPath,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_corners: CornerRadii,
    inner_corners: CornerRadii,
    corner_pieces: &[CenterPiece],
    k: usize,
    start_s: f64,
    w: f64,
    pad: f64,
    dash_on: f64,
    dash_period: f64,
    max_total_len: f64,
    is_huge: bool,
    visible_local_clip: Option<KurboRect>,
) {
    let (m_x, m_y) = corner_pair(mid_corners, k);
    if m_x <= 0.0 || m_y <= 0.0 {
        return;
    }
    let half = w * 0.5;
    let x_tan = m_x + half;
    let y_tan = m_y + half;

    // 视口粗裁：角外接框须同时覆全中线切点与 `inner_corners` 内孔角范围（防止 `mid_corners`
    // 比 `inner_corners` 叠角更紧时误裁可见内角）。
    let (i_rx, i_ry) = corner_pair(inner_corners, k);
    let max_x = x_tan.max(w + i_rx);
    let max_y = y_tan.max(w + i_ry);
    let extra_inner = (max_x - x_tan).max(max_y - y_tan).max(0.0);
    let vis_inflated =
        visible_local_clip.map(|r| r.inflate(w * 2.0 + extra_inner, w * 2.0 + extra_inner));
    if let Some(vis) = vis_inflated {
        let p0 = to_screen_corner(outer_rect, k, 0.0, 0.0);
        let p1 = to_screen_corner(outer_rect, k, max_x, max_y);
        let corner_bb = KurboRect::new(
            p0.x.min(p1.x),
            p0.y.min(p1.y),
            p0.x.max(p1.x),
            p0.y.max(p1.y),
        );
        if corner_bb.x1 < vis.x0
            || corner_bb.x0 > vis.x1
            || corner_bb.y1 < vis.y0
            || corner_bb.y0 > vis.y1
        {
            return;
        }
    }

    let mut mid_cubics = Vec::with_capacity(corner_pieces.len());
    let mut mid_cum = Vec::with_capacity(corner_pieces.len() + 1);
    mid_cum.push(0.0_f64);
    let mut total_k = 0.0_f64;
    for piece in corner_pieces {
        if let CenterPiece::Arc { p0, c1, c2, p1 } = *piece {
            let cb = CubicBez::new(p0, c1, c2, p1);
            total_k += cb.arclen(DASH_ACCURACY);
            mid_cubics.push(cb);
            mid_cum.push(total_k);
        }
    }
    if mid_cubics.is_empty() || !total_k.is_finite() || total_k <= 1e-12 {
        return;
    }

    // 超大盒或超大圆角按单调可见弧段收紧 `[v_a, v_b]`，保持 CPU 严格有界。
    let (v_a, v_b) = if let (true, Some(vis)) = (is_huge || total_k > max_total_len, vis_inflated) {
        let Some((lo, hi)) = visible_arclen_range(&mid_cubics, &mid_cum, vis) else {
            return;
        };
        if hi - lo > max_total_len {
            return;
        }
        (lo, hi)
    } else {
        (0.0, total_k)
    };
    let seg_eps = (total_k * 1e-9).max(1e-9);
    if v_b <= v_a + seg_eps {
        return;
    }

    // 构造外扩 `pad` 的精确外补齐曲线 `O*(u,v) = M(u,v) - (w/2 + pad)(u,v)`：
    // 两切点仍严格落在 `y = y_tan` 与 `x = x_tan` 切缝线上，同时消除与 `ring_clip` 外缘重合的双重 AA 变淡。
    let outer_star_rect = outer_rect.inflate(pad, pad);
    let mut single_outer = CornerRadii::ZERO;
    single_outer.shapes = outer_clamped.shapes;
    match k {
        0 => single_outer.tl = (x_tan + pad, y_tan + pad),
        1 => single_outer.tr = (x_tan + pad, y_tan + pad),
        2 => single_outer.br = (x_tan + pad, y_tan + pad),
        _ => single_outer.bl = (x_tan + pad, y_tan + pad),
    }
    let outer_star = superellipse::corner_shape_cubics(outer_star_rect, single_outer, k);

    // 构造受界内圆角域（`s_lo..s_hi`，服从 `inner_corners` 叠角裁剪与视口裁剪，并预计算 `Q -> M` 单调最近弧长 `q_s`）。
    let inner_domain = build_bounded_inner_domain(
        outer_rect,
        outer_clamped,
        inner_corners,
        k,
        &mid_cubics,
        &mid_cum,
        m_x,
        m_y,
        w,
        pad,
        visible_local_clip,
    );

    let mut base = ((start_s + v_a) / dash_period).floor() * dash_period;
    while base < start_s + v_b {
        let s_a = (base - start_s).max(v_a);
        let s_b = (base + dash_on - start_s).min(v_b);
        if s_b > s_a + seg_eps {
            if !outer_star.is_empty() {
                append_outer_ribbon(
                    unified,
                    &outer_star,
                    &mid_cubics,
                    &mid_cum,
                    total_k,
                    s_a,
                    s_b,
                    seg_eps,
                );
            }
            if let Some(ref dom) = inner_domain {
                append_inner_ribbon(
                    unified,
                    outer_rect,
                    k,
                    &mid_cubics,
                    &mid_cum,
                    dom,
                    w,
                    s_a,
                    s_b,
                    seg_eps,
                );
            }
        }
        base += dash_period;
    }
}

struct BoundedInnerDomain {
    s_lo: f64,
    s_hi: f64,
    /// 裁剪至 `[0, x_lim] × [0, y_lim]` 的中心线折线及其精确弧长。
    m_pts: Vec<Point>,
    m_s: Vec<f64>,
    /// 受界内曲线采样折线 `Q = B(M)` 及其在 `m_pts` 上单调非减的最近中心线弧长 `q_s`。
    q_pts: Vec<Point>,
    q_s: Vec<f64>,
}

#[allow(clippy::too_many_arguments)]
fn build_bounded_inner_domain(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    inner_corners: CornerRadii,
    k: usize,
    mid_cubics: &[CubicBez],
    mid_cum: &[f64],
    m_x: f64,
    m_y: f64,
    w: f64,
    pad: f64,
    visible_local_clip: Option<KurboRect>,
) -> Option<BoundedInnerDomain> {
    let half = w * 0.5;
    let x_tan = m_x + half;
    let y_tan = m_y + half;
    let hole_w = (outer_rect.width() - 2.0 * w).max(0.0);
    let hole_h = (outer_rect.height() - 2.0 * w).max(0.0);
    let (i_rx, i_ry) = corner_pair(inner_corners, k);
    // 仅当存在真实内孔圆角（`hole_w > 0 && hole_h > 0 && i_rx > 0 && i_ry > 0`）时才需要内补齐带；
    // 不可因 `x_tan <= w` 或 `y_tan <= w` 提前返回，因为邻角在 `mid_corners` 上触发叠角缩放后可能在
    // `inner_corners` 上归零释放比例，使 `i_rx > x_tan - w` 甚至 `x_tan <= w && i_rx > 0`。
    if hole_w <= 0.0 || hole_h <= 0.0 || i_rx <= 0.0 || i_ry <= 0.0 {
        return None;
    }
    // 始终以 `inner_corners` 的实际内孔半径为域界，保证覆盖 `ring_clip` 的真实内超椭圆曲线。
    let i_x0 = i_rx.clamp(0.0, hole_w);
    let i_y0 = i_ry.clamp(0.0, hole_h);
    let cand_pad_x = pad.min(0.45 * hole_w).min(i_x0);
    let cand_pad_y = pad.min(0.45 * hole_h).min(i_y0);
    // 仅当外推 `pad` 后的内曲线 `Q` 确实侵入对角 `opp = k ^ 2` 的真实圆角环带（按 W3C 单源
    // `superellipse_phi` 判定，涵盖凹角 `notch`/`scoop` 与紧贴对角 `bevel`/`round`/`squircle`）时
    // 才关闭 `pad`（同时也避免向塌缩对角孔内渗色）；相距较远的对角凸角继续保留完整 `pad` 防双重 AA 变淡。
    let opp = k ^ 2;
    let (opp_rx, opp_ry) = corner_pair(inner_corners, opp);
    let opp_shape = outer_clamped.shapes.to_array()[opp];
    let pad_intrudes_opp = opp_rx > 0.0
        && opp_ry > 0.0
        && !opp_shape.is_square()
        && i_x0 + opp_rx > hole_w
        && i_y0 + opp_ry > hole_h
        && padded_inner_curve_intrudes_opposite(
            outer_rect, k, mid_cubics, half, m_x, m_y, w, hole_w, hole_h, i_x0, i_y0, cand_pad_x,
            cand_pad_y, opp_rx, opp_ry, opp_shape,
        );
    let (pad_x, pad_y) = if pad_intrudes_opp {
        (0.0, 0.0)
    } else {
        (cand_pad_x, cand_pad_y)
    };
    let x_in = w + pad_x;
    let y_in = w + pad_y;
    let i_x = (i_x0 - pad_x).max(0.0);
    let i_y = (i_y0 - pad_y).max(0.0);
    let x_lim = x_in + i_x;
    let y_lim = y_in + i_y;

    // 当存在 `visible_local_clip` 时把内曲线采样窗与视口扩边求交，保证超大盒/超大圆角下
    // 顶点数与 CPU 严格受限于视口尺寸，同时留足 `3w + overflow + pad` 安全外框以保留可见区全部中轴邻域。
    let (clip_x0, clip_x1, clip_y0, clip_y1) = if let Some(vis) = visible_local_clip {
        let (a_x, a_y) = to_local_corner(outer_rect, k, Point::new(vis.x0, vis.y0));
        let (b_x, b_y) = to_local_corner(outer_rect, k, Point::new(vis.x1, vis.y1));
        let extra = 3.0 * w + (x_lim - x_tan).max(0.0).max((y_lim - y_tan).max(0.0)) + pad;
        let cx0 = (a_x.min(b_x) - extra).max(0.0);
        let cx1 = (a_x.max(b_x) + extra).min(x_lim.max(x_tan));
        let cy0 = (a_y.min(b_y) - extra).max(0.0);
        let cy1 = (a_y.max(b_y) + extra).min(y_lim.max(y_tan));
        if cx1 <= cx0 || cy1 <= cy0 {
            return None;
        }
        (cx0, cx1.min(x_lim), cy0, cy1.min(y_lim))
    } else {
        (0.0, x_lim, 0.0, y_lim)
    };
    if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
        return None;
    }

    let eval_b = |m_pt: Point| -> Point {
        let (lx, ly) = to_local_corner(outer_rect, k, m_pt);
        let u = (1.0 - (lx - half) / m_x).clamp(0.0, 1.0);
        let v = (1.0 - (ly - half) / m_y).clamp(0.0, 1.0);
        let bx = lx.max(x_in + i_x * (1.0 - u)).min(x_lim);
        let by = ly.max(y_in + i_y * (1.0 - v)).min(y_lim);
        to_screen_corner(outer_rect, k, bx, by)
    };

    let mut s_lo = f64::INFINITY;
    let mut s_hi = f64::NEG_INFINITY;
    let mut m_pts = Vec::with_capacity(mid_cubics.len() * 4 + 2);
    let mut m_s = Vec::with_capacity(mid_cubics.len() * 4 + 2);
    let mut q_pts = Vec::with_capacity(mid_cubics.len() * 4 + 2);
    // 中心线折线弦高上界严格远小于 `w / 2`（低至 `1e-6` 兼容极端缩放），使中心线侧埋入 Part A 内且零自交。
    let flatness_limit = (w * 0.05).clamp(1e-6, 0.25);

    for (idx, &cb) in mid_cubics.iter().enumerate() {
        let p0 = to_local_corner(outer_rect, k, cb.p0);
        let p1 = to_local_corner(outer_rect, k, cb.p1);
        let p2 = to_local_corner(outer_rect, k, cb.p2);
        let p3 = to_local_corner(outer_rect, k, cb.p3);
        let Some((tx0, tx1)) =
            monotonic_cubic_interval_1d(p0.0, p1.0, p2.0, p3.0, clip_x0, clip_x1)
        else {
            continue;
        };
        let Some((ty0, ty1)) =
            monotonic_cubic_interval_1d(p0.1, p1.1, p2.1, p3.1, clip_y0, clip_y1)
        else {
            continue;
        };
        let ta = tx0.max(ty0);
        let tb = tx1.min(ty1);
        if tb <= ta + 1e-12 {
            continue;
        }
        let seg_start = mid_cum[idx]
            + if ta > 1e-12 {
                cb.subsegment(0.0..ta).arclen(DASH_ACCURACY)
            } else {
                0.0
            };
        let sub = if ta > 1e-12 || tb < 1.0 - 1e-12 {
            cb.subsegment(ta..tb)
        } else {
            cb
        };
        let seg_end = seg_start + sub.arclen(DASH_ACCURACY);
        s_lo = s_lo.min(seg_start);
        s_hi = s_hi.max(seg_end);

        if m_pts.is_empty() {
            m_pts.push(sub.p0);
            m_s.push(seg_start);
            q_pts.push(eval_b(sub.p0));
        }
        sample_inner_cubic_rec(
            sub,
            seg_start,
            seg_end,
            flatness_limit,
            0,
            &eval_b,
            &mut m_pts,
            &mut m_s,
            &mut q_pts,
        );
    }

    if !s_lo.is_finite() || !s_hi.is_finite() || s_hi <= s_lo + 1e-9 || m_pts.len() < 2 {
        return None;
    }

    // 由三角不等式保证：任意曲线 `M` 的最近点连线彼此永不相交，故沿单调内曲线 `Q` 的最近中心线弧长
    // `s*(q)` 天然单调非减；配合单调游标 `m_cursor` 在线性摊还时间内完成预计算，前缀取 `max` 吸收浮点抖动。
    let mut q_s = Vec::with_capacity(q_pts.len());
    let mut mono_s = s_lo;
    let mut m_cursor = 0usize;
    for &q in &q_pts {
        let (s, best_seg) = closest_arclen_from(&m_pts, &m_s, q, m_cursor);
        m_cursor = best_seg.saturating_sub(1);
        mono_s = mono_s.max(s.clamp(s_lo, s_hi));
        q_s.push(mono_s);
    }

    Some(BoundedInnerDomain {
        s_lo,
        s_hi,
        m_pts,
        m_s,
        q_pts,
        q_s,
    })
}

/// 沿 `mid_cubics` 采样带 `pad` 外推的内曲线 `Q_padded`，按单源 `superellipse::superellipse_phi`
/// 判定是否侵入对角 `opp = k ^ 2` 在内孔中的真实圆角环带。
#[allow(clippy::too_many_arguments)]
fn padded_inner_curve_intrudes_opposite(
    outer_rect: KurboRect,
    k: usize,
    mid_cubics: &[CubicBez],
    half: f64,
    m_x: f64,
    m_y: f64,
    w: f64,
    hole_w: f64,
    hole_h: f64,
    i_x0: f64,
    i_y0: f64,
    pad_x: f64,
    pad_y: f64,
    opp_rx: f64,
    opp_ry: f64,
    opp_shape: zenui_style::cascade::CornerShapeVal,
) -> bool {
    let x_in = w + pad_x;
    let y_in = w + pad_y;
    let i_x = (i_x0 - pad_x).max(0.0);
    let i_y = (i_y0 - pad_y).max(0.0);
    let x_lim = x_in + i_x;
    let y_lim = y_in + i_y;
    let hole_x1 = w + hole_w;
    let hole_y1 = w + hole_h;
    const TS: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];

    for &cb in mid_cubics {
        for &t in &TS {
            let (lx, ly) = to_local_corner(outer_rect, k, cb.eval(t));
            let u = (1.0 - (lx - half) / m_x).clamp(0.0, 1.0);
            let v = (1.0 - (ly - half) / m_y).clamp(0.0, 1.0);
            let bx = lx.max(x_in + i_x * (1.0 - u)).min(x_lim);
            let by = ly.max(y_in + i_y * (1.0 - v)).min(y_lim);
            let dx = hole_x1 - bx;
            let dy = hole_y1 - by;
            if dx >= opp_rx - 1e-3 || dy >= opp_ry - 1e-3 {
                continue;
            }
            if opp_shape.is_notch() {
                return true;
            }
            let s_opp = (dx / opp_rx).max(0.0);
            let t_opp = (dy / opp_ry).max(0.0);
            if t_opp < superellipse::superellipse_phi(s_opp, opp_shape) + 1e-4 {
                return true;
            }
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn sample_inner_cubic_rec(
    cb: CubicBez,
    s_start: f64,
    s_end: f64,
    flatness_limit: f64,
    depth: u8,
    eval_b: &impl Fn(Point) -> Point,
    m_pts: &mut Vec<Point>,
    m_s: &mut Vec<f64>,
    q_pts: &mut Vec<Point>,
) {
    if depth < MAX_INNER_SUBDIV_DEPTH {
        let d1 = cb.p1.distance(cb.p0.lerp(cb.p3, 1.0 / 3.0));
        let d2 = cb.p2.distance(cb.p0.lerp(cb.p3, 2.0 / 3.0));
        if d1.max(d2) > flatness_limit {
            let left = cb.subsegment(0.0..0.5);
            let right = cb.subsegment(0.5..1.0);
            let s_mid = (s_start + left.arclen(DASH_ACCURACY)).clamp(s_start, s_end);
            sample_inner_cubic_rec(
                left,
                s_start,
                s_mid,
                flatness_limit,
                depth + 1,
                eval_b,
                m_pts,
                m_s,
                q_pts,
            );
            sample_inner_cubic_rec(
                right,
                s_mid,
                s_end,
                flatness_limit,
                depth + 1,
                eval_b,
                m_pts,
                m_s,
                q_pts,
            );
            return;
        }
    }
    let q_pt = eval_b(cb.p3);
    let dup = m_pts.last().is_some_and(|p| p.distance(cb.p3) <= 1e-9)
        && q_pts.last().is_some_and(|p| p.distance(q_pt) <= 1e-9);
    if !dup {
        m_pts.push(cb.p3);
        m_s.push(s_end);
        q_pts.push(q_pt);
    }
}

fn visible_arclen_range(cubics: &[CubicBez], cum: &[f64], vis: KurboRect) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for (idx, &cb) in cubics.iter().enumerate() {
        let Some((tx0, tx1)) =
            monotonic_cubic_interval_1d(cb.p0.x, cb.p1.x, cb.p2.x, cb.p3.x, vis.x0, vis.x1)
        else {
            continue;
        };
        let Some((ty0, ty1)) =
            monotonic_cubic_interval_1d(cb.p0.y, cb.p1.y, cb.p2.y, cb.p3.y, vis.y0, vis.y1)
        else {
            continue;
        };
        let ta = tx0.max(ty0);
        let tb = tx1.min(ty1);
        if tb <= ta + 1e-12 {
            continue;
        }
        let s0 = cum[idx]
            + if ta > 1e-12 {
                cb.subsegment(0.0..ta).arclen(DASH_ACCURACY)
            } else {
                0.0
            };
        let s1 = cum[idx]
            + if tb < 1.0 - 1e-12 {
                cb.subsegment(0.0..tb).arclen(DASH_ACCURACY)
            } else {
                cum[idx + 1] - cum[idx]
            };
        lo = lo.min(s0);
        hi = hi.max(s1);
    }
    (lo.is_finite() && hi.is_finite() && hi > lo).then_some((lo, hi))
}

#[allow(clippy::too_many_arguments)]
fn append_outer_ribbon(
    unified: &mut BezPath,
    outer_star: &[CubicBez],
    mid_cubics: &[CubicBez],
    mid_cum: &[f64],
    total_k: f64,
    s_a: f64,
    s_b: f64,
    seg_eps: f64,
) {
    let (theta_a, m_a, t_a) = locate_on_cubics(mid_cubics, mid_cum, s_a);
    let (theta_b, m_b, t_b) = locate_on_cubics(mid_cubics, mid_cum, s_b);
    let alpha_a = if s_a <= seg_eps {
        (0usize, 0.0_f64)
    } else {
        find_cubics_normal_crossing(outer_star, m_a, t_a)
    };
    let alpha_b = if s_b >= total_k - seg_eps {
        (outer_star.len() - 1, 1.0_f64)
    } else {
        find_cubics_normal_crossing(outer_star, m_b, t_b)
    };
    if !param_strictly_less(alpha_a, alpha_b) {
        return;
    }
    let o_start = eval_cubic_param(outer_star, alpha_a);
    unified.move_to(o_start);
    append_cubics_subrange(unified, outer_star, alpha_a, alpha_b);
    unified.line_to(m_b);
    append_cubics_subrange_rev(unified, mid_cubics, theta_a, theta_b);
    unified.close_path();
    let _ = m_a;
}

// 沿预计算的单调最近弧长映射 `Q*(s)` 构造活跃虚段 `[s_ia, s_ib]` 的顺时针 Voronoi 封闭带，
// 在内切点处经两段式精确 Voronoi 边界 `M(s) -> C(s) -> Q*(s)`（沿 `Cap::Butt` 内法线行进至
// 中轴线拐点 `C(s)` 后沿中轴线抵 `Q*(s)`）并裁至 `lx >= w && ly >= w` 内孔象限：
// - 光滑区域内 `M(s) -> C(s)` 直接以精确 `Cap::Butt` 法线抵达 `Q`，拐角处自动止于中轴线（零跨臂渗入）；
// - 任意相邻虚线段逐比特共享 `M(s) <-> C(s) <-> Q*(s)` 切边，保证零分区裂缝、零内拐角截断与严格顺时针绕向。
#[allow(clippy::too_many_arguments)]
fn append_inner_ribbon(
    unified: &mut BezPath,
    outer_rect: KurboRect,
    k: usize,
    mid_cubics: &[CubicBez],
    mid_cum: &[f64],
    dom: &BoundedInnerDomain,
    w: f64,
    s_a: f64,
    s_b: f64,
    seg_eps: f64,
) {
    let s_ia = s_a.max(dom.s_lo);
    let s_ib = s_b.min(dom.s_hi);
    if s_ib <= s_ia + seg_eps {
        return;
    }
    let (ia, _) = eval_polyline_at_s(&dom.m_pts, &dom.m_s, s_ia);
    let (ib, _) = eval_polyline_at_s(&dom.m_pts, &dom.m_s, s_ib);
    let (_, ma, ta) = locate_on_cubics(mid_cubics, mid_cum, s_ia);
    let (_, mb, tb) = locate_on_cubics(mid_cubics, mid_cum, s_ib);
    let (ja, qa) = eval_q_star(&dom.m_pts, &dom.m_s, &dom.q_pts, &dom.q_s, s_ia);
    let (jb, qb) = eval_q_star(&dom.m_pts, &dom.m_s, &dom.q_pts, &dom.q_s, s_ib);

    let ca = if s_a > dom.s_lo + seg_eps {
        medial_corner_pt(&dom.m_pts, &dom.m_s, &dom.q_pts, s_ia, ma, ta, qa)
    } else {
        None
    };
    let cb = if s_b < dom.s_hi - seg_eps {
        medial_corner_pt(&dom.m_pts, &dom.m_s, &dom.q_pts, s_ib, mb, tb, qb)
    } else {
        None
    };

    let mut poly = Vec::with_capacity(ib.saturating_sub(ia) + jb.saturating_sub(ja) + 8);
    let push_unique = |buf: &mut Vec<Point>, pt: Point| {
        if buf.last().is_none_or(|p| p.distance(pt) > 1e-9) {
            buf.push(pt);
        }
    };
    push_unique(&mut poly, ma);
    for &pt in &dom.m_pts[(ia + 1).min(dom.m_pts.len())..=ib.min(dom.m_pts.len() - 1)] {
        push_unique(&mut poly, pt);
    }
    push_unique(&mut poly, mb);
    // 若起止切点落入同一中轴阶跃区间（`qa == qb` 且两侧均止于中轴线 `ca`/`cb`），
    // 直接沿中轴线连接 `cb -> ca`，跳过退化尖刺 `cb -> Q_medial -> ca` 以杜绝椭圆弯曲中轴上的蝴蝶结自交。
    let same_medial_jump = ca.is_some() && cb.is_some() && qa.distance(qb) <= 1e-6;
    if let Some(c) = cb {
        push_unique(&mut poly, c);
    }
    if !same_medial_jump {
        push_unique(&mut poly, qb);
        for &pt in dom.q_pts[(ja + 1).min(dom.q_pts.len())..=jb.min(dom.q_pts.len() - 1)]
            .iter()
            .rev()
        {
            push_unique(&mut poly, pt);
        }
        push_unique(&mut poly, qa);
    }
    if let Some(c) = ca {
        push_unique(&mut poly, c);
    }
    if poly.len() >= 2
        && poly
            .first()
            .expect("len >= 2")
            .distance(*poly.last().expect("len >= 2"))
            <= 1e-9
    {
        poly.pop();
    }
    if poly.len() < 3 {
        return;
    }
    // 裁至内孔象限 `lx >= w && ly >= w`，杜绝切边在 `Part A` 覆盖区内越出 `Cap::Butt` 端面。
    poly = clip_polygon_halfplane(&poly, |p| to_local_corner(outer_rect, k, p).0 - w);
    if poly.len() < 3 {
        return;
    }
    poly = clip_polygon_halfplane(&poly, |p| to_local_corner(outer_rect, k, p).1 - w);
    if poly.len() < 3 || signed_area_cw(&poly) <= 1e-12 {
        return;
    }
    unified.move_to(poly[0]);
    for &pt in &poly[1..] {
        unified.line_to(pt);
    }
    unified.close_path();
}

/// 沿精确光滑三次切线的内法线射线 `m_pt + lam * n_in` 求其离开 `m_pt` Voronoi 单元（抵达 `q_pts` 或中轴线）
/// 的精确拐点 `C`。相切圆盘包含性保证 `min_dist_for_medial(...) >= lam` 关于 `lam` 严格单调，二分恒收敛。
fn medial_corner_pt(
    m_pts: &[Point],
    m_s: &[f64],
    q_pts: &[Point],
    s_cut: f64,
    m_pt: Point,
    t_vec: Vec2,
    q_pt: Point,
) -> Option<Point> {
    let n_in = Vec2::new(-t_vec.y, t_vec.x);
    let mut ray_q: Option<f64> = None;
    for seg in q_pts.windows(2) {
        let s = seg[1] - seg[0];
        let denom = s.cross(n_in);
        if denom.abs() <= 1e-12 {
            continue;
        }
        let r = seg[0] - m_pt;
        let lam = s.cross(r) / denom;
        let u = n_in.cross(r) / denom;
        if (-1e-9..=1.0 + 1e-9).contains(&u) && lam >= -1e-9 {
            let clamped = lam.max(0.0);
            if ray_q.is_none_or(|best| clamped < best) {
                ray_q = Some(clamped);
            }
        }
    }
    let mut hi = ray_q.unwrap_or_else(|| m_pt.distance(q_pt));
    if hi <= 1e-9 {
        return None;
    }
    let cut_seg = m_s.partition_point(|&v| v < s_cut).saturating_sub(1);
    let medial_tol = (hi * 1e-5).min(1e-4);
    if min_dist_for_medial(m_pts, cut_seg, m_pt + n_in * hi) >= hi - medial_tol {
        return ray_q.map(|lam| m_pt + n_in * lam);
    }
    let mut lo = 0.0_f64;
    for _ in 0..22 {
        let mid = 0.5 * (lo + hi);
        if min_dist_for_medial(m_pts, cut_seg, m_pt + n_in * mid) >= mid - medial_tol {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(m_pt + n_in * lo)
}

/// 求点 `p` 到 `m_pts` 的中轴判定距离：全部顶点均严格落在光滑凸曲线 `M` 上（零内凹弦高），
/// 同时对非邻接直段（`i` 不在 `cut_seg ± 2`）做线段投影，兼顾高阶直臂精确距离与近切点零折线误触发。
fn min_dist_for_medial(m_pts: &[Point], cut_seg: usize, p: Point) -> f64 {
    let mut best_d2 = f64::INFINITY;
    for &v in m_pts {
        best_d2 = best_d2.min((p - v).hypot2());
    }
    let skip_lo = cut_seg.saturating_sub(2);
    let skip_hi = cut_seg.saturating_add(2);
    for i in 0..m_pts.len().saturating_sub(1) {
        if (skip_lo..=skip_hi).contains(&i) {
            continue;
        }
        let a = m_pts[i];
        let b = m_pts[i + 1];
        let ab = b - a;
        let len2 = ab.hypot2();
        let t = if len2 <= 1e-24 {
            0.0
        } else {
            ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
        };
        best_d2 = best_d2.min((p - (a + ab * t)).hypot2());
    }
    best_d2.sqrt()
}

/// 求点 `q` 在折线 `(pts, s_vals)` 上的精确最近投影弧长。
fn closest_arclen_on_polyline(pts: &[Point], s_vals: &[f64], q: Point) -> f64 {
    closest_arclen_from(pts, s_vals, q, 0).0
}

/// 从 `start_seg` 起求点 `q` 在折线 `(pts, s_vals)` 上的最近投影弧长与命中段索引。
fn closest_arclen_from(pts: &[Point], s_vals: &[f64], q: Point, start_seg: usize) -> (f64, usize) {
    let seg_count = pts.len().saturating_sub(1);
    let mut best_d2 = f64::INFINITY;
    let mut best_seg = start_seg.min(seg_count.saturating_sub(1));
    let mut best_s = s_vals[best_seg];
    for i in start_seg.min(seg_count)..seg_count {
        let a = pts[i];
        let b = pts[i + 1];
        let ab = b - a;
        let len2 = ab.hypot2();
        let t = if len2 <= 1e-24 {
            0.0
        } else {
            ((q - a).dot(ab) / len2).clamp(0.0, 1.0)
        };
        let proj = a + ab * t;
        let d2 = (q - proj).hypot2();
        if d2 < best_d2 {
            best_d2 = d2;
            best_seg = i;
            best_s = s_vals[i] + (s_vals[i + 1] - s_vals[i]) * t;
        }
    }
    (best_s, best_seg)
}

/// 在单调非减最近弧长表 `(q_pts, q_s)` 上定位 `s*(q)` 跨越 `s` 的精确交点 `Q*(s)`。
/// 跨越中轴线时 `s*(q)` 在单段内发生阶跃跳变，必须沿该段对 `closest_arclen_on_polyline` 二分，
/// 不能按 `q_s` 线性插值，否则会把阶跃涂抹到整条粗折线段上。
fn eval_q_star(
    m_pts: &[Point],
    m_s: &[f64],
    q_pts: &[Point],
    q_s: &[f64],
    s: f64,
) -> (usize, Point) {
    let last = q_pts.len() - 1;
    if s <= q_s[0] {
        return (0, q_pts[0]);
    }
    if s >= q_s[last] {
        return (last, q_pts[last]);
    }
    let hi = q_s.partition_point(|&v| v < s);
    let lo = hi - 1;
    let a = q_pts[lo];
    let b = q_pts[hi];
    if a.distance(b) <= 1e-12 {
        return (lo, a);
    }
    let mut t_lo = 0.0_f64;
    let mut t_hi = 1.0_f64;
    for _ in 0..18 {
        let t_mid = 0.5 * (t_lo + t_hi);
        if closest_arclen_on_polyline(m_pts, m_s, a.lerp(b, t_mid)) < s {
            t_lo = t_mid;
        } else {
            t_hi = t_mid;
        }
    }
    (lo, a.lerp(b, 0.5 * (t_lo + t_hi)))
}

/// 在单调非减弧长表 `(pts, s_vals)` 上线性插值 `s`，返回所在段下界索引与插值点。
fn eval_polyline_at_s(pts: &[Point], s_vals: &[f64], s: f64) -> (usize, Point) {
    let last = pts.len() - 1;
    if s <= s_vals[0] {
        return (0, pts[0]);
    }
    if s >= s_vals[last] {
        return (last, pts[last]);
    }
    let hi = s_vals.partition_point(|&v| v < s);
    let lo = hi - 1;
    let ds = s_vals[hi] - s_vals[lo];
    let t = if ds <= 1e-15 {
        0.0
    } else {
        ((s - s_vals[lo]) / ds).clamp(0.0, 1.0)
    };
    (lo, pts[lo].lerp(pts[hi], t))
}

/// 屏幕坐标系（`+x` 向右、`+y` 向下）下多边形的两倍顺时针有向面积（以 `poly[0]` 为原点防大坐标相消）。
fn signed_area_cw(poly: &[Point]) -> f64 {
    if poly.len() < 3 {
        return 0.0;
    }
    let origin = poly[0];
    let mut area2 = 0.0_f64;
    let mut prev = poly[poly.len() - 1] - origin;
    for &curr_pt in poly {
        let curr = curr_pt - origin;
        area2 += prev.x * curr.y - curr.x * prev.y;
        prev = curr;
    }
    area2
}

/// 用半平面 `signed_dist(p) >= 0` 执行 Sutherland-Hodgman 裁剪并剔除退化重合顶点。
fn clip_polygon_halfplane(poly: &[Point], signed_dist: impl Fn(Point) -> f64) -> Vec<Point> {
    if poly.len() < 3 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(poly.len() + 2);
    let mut prev = *poly.last().expect("poly >= 3");
    let mut prev_d = signed_dist(prev);
    let mut prev_in = prev_d >= -1e-12;
    for &curr in poly {
        let curr_d = signed_dist(curr);
        let curr_in = curr_d >= -1e-12;
        if curr_in != prev_in {
            let denom = prev_d - curr_d;
            if denom.abs() > 1e-15 {
                let t = (prev_d / denom).clamp(0.0, 1.0);
                let hit = prev.lerp(curr, t);
                if out.last().is_none_or(|p: &Point| p.distance(hit) > 1e-9) {
                    out.push(hit);
                }
            }
        }
        if curr_in && out.last().is_none_or(|p: &Point| p.distance(curr) > 1e-9) {
            out.push(curr);
        }
        prev = curr;
        prev_d = curr_d;
        prev_in = curr_in;
    }
    if out.len() >= 2
        && out
            .first()
            .expect("len >= 2")
            .distance(*out.last().expect("len >= 2"))
            <= 1e-9
    {
        out.pop();
    }
    out
}

fn locate_on_cubics(cubics: &[CubicBez], cum: &[f64], s: f64) -> ((usize, f64), Point, Vec2) {
    let last = cubics.len() - 1;
    let total = cum[cubics.len()];
    let s_clamped = s.clamp(0.0, total);
    let idx = match cum.binary_search_by(|v| v.total_cmp(&s_clamped)) {
        Ok(i) => i.min(last),
        Err(i) => i.saturating_sub(1).min(last),
    };
    let cb = cubics[idx];
    let seg_len = cum[idx + 1] - cum[idx];
    let local_s = (s_clamped - cum[idx]).clamp(0.0, seg_len.max(0.0));
    let t = if seg_len <= 1e-15 || local_s <= 0.0 {
        0.0
    } else if local_s >= seg_len {
        1.0
    } else {
        cb.inv_arclen(local_s, DASH_ACCURACY).clamp(0.0, 1.0)
    };
    let pt = cb.eval(t);
    let tan = cubic_unit_tangent(cb, t);
    ((idx, t), pt, tan)
}

fn cubic_unit_tangent(cb: CubicBez, t: f64) -> Vec2 {
    let d = cb.deriv().eval(t).to_vec2();
    let len = d.hypot();
    if len > 1e-12 {
        return d / len;
    }
    let dt = 1e-4;
    let diff = if t + dt <= 1.0 {
        cb.eval(t + dt) - cb.eval(t)
    } else {
        cb.eval(t) - cb.eval((t - dt).max(0.0))
    };
    let dlen = diff.hypot();
    if dlen > 1e-12 {
        return diff / dlen;
    }
    let chord = cb.p3 - cb.p0;
    let chord_len = chord.hypot();
    if chord_len > 1e-12 {
        chord / chord_len
    } else {
        Vec2::new(1.0, 0.0)
    }
}

fn find_cubics_normal_crossing(cubics: &[CubicBez], m_pt: Point, t_vec: Vec2) -> (usize, f64) {
    let g = |p: Point| (p - m_pt).dot(t_vec);
    if g(cubics[0].p0) >= 0.0 {
        return (0, 0.0);
    }
    let last = cubics.len() - 1;
    if g(cubics[last].p3) <= 0.0 {
        return (last, 1.0);
    }
    for (idx, &cb) in cubics.iter().enumerate() {
        if g(cb.p3) >= 0.0 {
            let mut lo = 0.0_f64;
            let mut hi = 1.0_f64;
            for _ in 0..44 {
                let mid = 0.5 * (lo + hi);
                if g(cb.eval(mid)) < 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return (idx, 0.5 * (lo + hi));
        }
    }
    (last, 1.0)
}

#[inline]
fn param_strictly_less(a: (usize, f64), b: (usize, f64)) -> bool {
    a.0 < b.0 || (a.0 == b.0 && a.1 + 1e-12 < b.1)
}

#[inline]
fn eval_cubic_param(cubics: &[CubicBez], p: (usize, f64)) -> Point {
    cubics[p.0].eval(p.1)
}

fn append_cubics_subrange(
    out: &mut BezPath,
    cubics: &[CubicBez],
    a: (usize, f64),
    b: (usize, f64),
) {
    if a.0 == b.0 {
        if b.1 > a.1 + 1e-12 {
            let sub = cubics[a.0].subsegment(a.1..b.1);
            out.curve_to(sub.p1, sub.p2, sub.p3);
        }
        return;
    }
    if a.1 < 1.0 - 1e-12 {
        let sub = cubics[a.0].subsegment(a.1..1.0);
        out.curve_to(sub.p1, sub.p2, sub.p3);
    }
    for c in &cubics[(a.0 + 1)..b.0] {
        out.curve_to(c.p1, c.p2, c.p3);
    }
    if b.1 > 1e-12 {
        let sub = cubics[b.0].subsegment(0.0..b.1);
        out.curve_to(sub.p1, sub.p2, sub.p3);
    }
}

fn append_cubics_subrange_rev(
    out: &mut BezPath,
    cubics: &[CubicBez],
    a: (usize, f64),
    b: (usize, f64),
) {
    if a.0 == b.0 {
        if b.1 > a.1 + 1e-12 {
            let sub = cubics[a.0].subsegment(a.1..b.1);
            out.curve_to(sub.p2, sub.p1, sub.p0);
        }
        return;
    }
    if b.1 > 1e-12 {
        let sub = cubics[b.0].subsegment(0.0..b.1);
        out.curve_to(sub.p2, sub.p1, sub.p0);
    }
    for c in cubics[(a.0 + 1)..b.0].iter().rev() {
        out.curve_to(c.p2, c.p1, c.p0);
    }
    if a.1 < 1.0 - 1e-12 {
        let sub = cubics[a.0].subsegment(a.1..1.0);
        out.curve_to(sub.p2, sub.p1, sub.p0);
    }
}

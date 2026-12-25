// ============================================================================
// Pipeline 1: 实例化圆角矩形 + 实线/虚线边框 + 2-stop sRGB 线性渐变
// ============================================================================

struct QuadVsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) radii: vec4<f32>,
    @location(3) border_widths: vec4<f32>,
    @location(4) bg_color: vec4<f32>,
    @location(5) border_or_bg2: vec4<f32>,
    @location(6) extra: vec4<f32>,
};

struct QuadVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) radii: vec4<f32>,
    @location(3) border_widths: vec4<f32>,
    @location(4) bg_color: vec4<f32>,
    @location(5) border_or_bg2: vec4<f32>,
    @location(6) extra: vec4<f32>,
};

@vertex
fn vs_quad(in: QuadVsIn) -> QuadVsOut {
    // 紧包 `bounds ∩ clip_rect` 并各外扩 1px 覆盖亚像素抗锯齿边缘；完全被裁剪时退化为零面积三角形。
    let x0 = max(floor(in.bounds.x), floor(in.clip_rect.x)) - 1.0;
    let y0 = max(floor(in.bounds.y), floor(in.clip_rect.y)) - 1.0;
    let x1 = min(ceil(in.bounds.z), ceil(in.clip_rect.z)) + 1.0;
    let y1 = min(ceil(in.bounds.w), ceil(in.clip_rect.w)) + 1.0;

    var out: QuadVsOut;
    if x1 <= x0 || y1 <= y0 {
        out.position = vec4<f32>(-2.0, -2.0, 0.0, 1.0);
    } else {
        let u = f32(in.vi & 1u);
        let v = f32((in.vi >> 1u) & 1u);
        let px = vec2<f32>(mix(x0, x1, u), mix(y0, y1, v));
        out.position = px_to_ndc(px);
    }
    out.bounds = in.bounds;
    out.clip_rect = in.clip_rect;
    out.radii = in.radii;
    out.border_widths = in.border_widths;
    out.bg_color = in.bg_color;
    out.border_or_bg2 = in.border_or_bg2;
    out.extra = in.extra;
    return out;
}

fn dash_1d_cov(
    s_val: f32,
    total_perim: f32,
    dash_len: f32,
    period: f32,
    seam_fused: bool,
    end_phase: f32,
) -> f32 {
    let s = clamp(s_val, 0.0, total_perim);
    if seam_fused {
        if s < 1.0 {
            let dist_prev_gap = s + end_phase;
            let dist_next_gap = dash_len - s;
            return clamp(min(dist_prev_gap, dist_next_gap) + 0.5, 0.0, 1.0);
        }
        if s > total_perim - 1.0 {
            let dist_prev_gap = s - (total_perim - end_phase);
            let dist_next_gap = (total_perim - s) + dash_len;
            return clamp(min(dist_prev_gap, dist_next_gap) + 0.5, 0.0, 1.0);
        }
    } else if end_phase > dash_len + 1e-4 {
        if s > total_perim - 1.0 {
            let tail_start = total_perim - end_phase;
            let tail_dash_end = tail_start + dash_len;
            let tail_cov = clamp((s - tail_start) + 0.5, 0.0, 1.0)
                - clamp((s - tail_dash_end) + 0.5, 0.0, 1.0);
            let wrap_next_cov = clamp((s - total_perim) + 0.5, 0.0, 1.0);
            return clamp(tail_cov + wrap_next_cov, 0.0, 1.0);
        }
        if s < 1.0 {
            let head_cov = clamp(s + 0.5, 0.0, 1.0) - clamp(s - dash_len + 0.5, 0.0, 1.0);
            let prev_tail_gap = end_phase - dash_len;
            let wrap_prev_cov = clamp(0.5 - (s + prev_tail_gap), 0.0, 1.0);
            return clamp(head_cov + wrap_prev_cov, 0.0, 1.0);
        }
    }
    let phase = s - floor(s / period) * period;
    let cov = clamp(phase + 0.5, 0.0, 1.0)
        - clamp(phase - dash_len + 0.5, 0.0, 1.0)
        + clamp(phase - period + 0.5, 0.0, 1.0);
    return clamp(cov, 0.0, 1.0);
}

fn corner_dash_crosses(s_corner: f32, period: f32, dash_len: f32) -> bool {
    let ph = s_corner - floor(s_corner / period) * period;
    return ph > 1e-4 && ph < dash_len - 1e-4;
}

// 计算 1D 查询区间 `[u_lo, u_hi]` 与单条直边虚线集合的交集总长度（精确闭式，O(1) 至多 3 段）：
// 尖角 `Cap::Butt` 严格截断于 `[0, edge_len]`，无跨角回绕；尖角 `Join::Miter` 向外延伸 `±half`；
// 圆角切点（`start_is_rounded`/`end_is_rounded`）沿切线平滑跨越 0.5px 抗锯齿带宽，避免接缝缺口。
fn straight_edge_dash_len_1d(
    u_lo: f32,
    u_hi: f32,
    edge_len: f32,
    s_edge_start: f32,
    start_is_rounded: bool,
    end_is_rounded: bool,
    miter_start: bool,
    miter_end: bool,
    half: f32,
    total_perim: f32,
    dash_len: f32,
    period: f32,
    seam_fused: bool,
    end_phase: f32,
) -> f32 {
    if u_hi <= u_lo {
        return 0.0;
    }
    let dom_lo = select(select(0.0, -half, miter_start), -0.5, start_is_rounded);
    let dom_hi = select(
        select(edge_len, edge_len + half, miter_end),
        edge_len + 0.5,
        end_is_rounded,
    );
    let q0 = max(u_lo, dom_lo);
    let q1 = min(u_hi, dom_hi);
    if q1 <= q0 {
        return 0.0;
    }

    let is_loop_start = s_edge_start <= 1e-4;
    let is_loop_end = (s_edge_start + edge_len) >= total_perim - 1e-4;
    let s_mid = s_edge_start + 0.5 * (q0 + q1);
    let k0 = floor(s_mid / period);
    var acc = 0.0;

    for (var dk: i32 = -1; dk <= 1; dk = dk + 1) {
        let k = k0 + f32(dk);
        let k_start = k * period;
        if k < 0.0 {
            if k > -1.5 && start_is_rounded && is_loop_start && !seam_fused {
                let s_last = floor(max(total_perim - 1e-4, 0.0) / period) * period;
                let a = s_last - total_perim;
                let b = min(s_last + dash_len, total_perim) - total_perim;
                acc = acc + max(min(q1, b) - max(q0, a), 0.0);
            }
            continue;
        }
        if k_start >= total_perim - 1e-4 {
            if k_start < total_perim + period - 1e-4 && end_is_rounded && is_loop_end && !seam_fused {
                let a = edge_len;
                let b = edge_len + dash_len;
                acc = acc + max(min(q1, b) - max(q0, a), 0.0);
            }
            continue;
        }
        let s_a = k_start;
        let s_b = min(k_start + dash_len, total_perim);
        var a = s_a - s_edge_start;
        var b = s_b - s_edge_start;
        if miter_start && ((a < -1e-4 && b > 1e-4) || (is_loop_start && seam_fused && k < 0.5)) {
            a = min(a, -half);
        }
        if miter_end
            && ((a < edge_len - 1e-4 && b > edge_len + 1e-4)
                || (is_loop_end && seam_fused && s_b >= total_perim - 1e-4))
        {
            b = max(b, edge_len + half);
        }
        if start_is_rounded && is_loop_start && seam_fused && k < 0.5 {
            a = min(a, -end_phase);
        }
        if end_is_rounded && is_loop_end && seam_fused && s_b >= total_perim - 1e-4 {
            b = max(b, edge_len + dash_len);
        }
        acc = acc + max(min(q1, b) - max(q0, a), 0.0);
    }
    return clamp(acc, 0.0, q1 - q0);
}

// 闭式等宽圆角矩形虚线像素覆盖面积 `cov_bd ∈ [0, cov_ring]`（严格对齐 `paint/border.rs`：
// `3w` 实段 / `2w` 间断、`Cap::Butt` + `Join::Miter`）：
// - 圆角弧象限采用闭区间划分并直接按精确弧长乘 `cov_ring`（消除奇数直径 `rounded-full` 切线空洞）；
// - 直边与尖角采用四条带容斥定理 `Area(H ∪ V) = A(H) + A(V) - A(H ∩ V)`，杜绝分数 DPI 二次衰减、
//   端帽双重抗锯齿、空隙幽灵像素与尖角斜切变暗。
fn dashed_border_coverage(
    pos: vec2<f32>,
    bounds: vec4<f32>,
    clip_rect: vec4<f32>,
    radii: vec4<f32>,
    w: f32,
    cov_ring: f32,
) -> f32 {
    let half = 0.5 * w;
    let mx0 = bounds.x + half;
    let my0 = bounds.y + half;
    let mx1 = bounds.z - half;
    let my1 = bounds.w - half;
    let mw = max(mx1 - mx0, 0.0);
    let mh = max(my1 - my0, 0.0);
    if mw <= 1e-4 || mh <= 1e-4 {
        return cov_ring;
    }

    var mr = max(radii - vec4<f32>(half), vec4<f32>(0.0));
    let sum_top = mr.x + mr.y;
    let sum_bot = mr.w + mr.z;
    let sum_lft = mr.x + mr.w;
    let sum_rgt = mr.y + mr.z;
    let f_top = select(1.0, mw / sum_top, sum_top > 0.0);
    let f_bot = select(1.0, mw / sum_bot, sum_bot > 0.0);
    let f_lft = select(1.0, mh / sum_lft, sum_lft > 0.0);
    let f_rgt = select(1.0, mh / sum_rgt, sum_rgt > 0.0);
    mr = mr * clamp(min(min(f_top, f_bot), min(f_lft, f_rgt)), 0.0, 1.0);

    let half_pi = 1.5707963268;
    let l_top = max((mx1 - mr.y) - (mx0 + mr.x), 0.0);
    let a_tr = half_pi * mr.y;
    let l_right = max((my1 - mr.z) - (my0 + mr.y), 0.0);
    let a_br = half_pi * mr.z;
    let l_bot = max((mx1 - mr.z) - (mx0 + mr.w), 0.0);
    let a_bl = half_pi * mr.w;
    let l_left = max((my1 - mr.w) - (my0 + mr.x), 0.0);
    let a_tl = half_pi * mr.x;

    let s_tr = l_top;
    let s_right = s_tr + a_tr;
    let s_br = s_right + l_right;
    let s_bot = s_br + a_br;
    let s_bl = s_bot + l_bot;
    let s_left = s_bl + a_bl;
    let s_tl = s_left + l_left;
    let total_perim = s_tl + a_tl;
    if total_perim <= 1e-6 {
        return cov_ring;
    }

    let period = 5.0 * w;
    let dash_len = 3.0 * w;
    let end_phase = total_perim - floor(total_perim / period) * period;
    let seam_fused = end_phase > 1e-4 && end_phase <= dash_len + 1e-4;

    let r_tl = mr.x > 1e-6;
    let r_tr = mr.y > 1e-6;
    let r_br = mr.z > 1e-6;
    let r_bl = mr.w > 1e-6;

    // 1. 圆角弧象限（闭区间划分覆盖零长直边切线，顺时针弧长严格单调递增）。
    if r_tl && pos.x <= mx0 + mr.x && pos.y <= my0 + mr.x {
        let s = s_tl + mr.x * atan2((my0 + mr.x) - pos.y, (mx0 + mr.x) - pos.x);
        return cov_ring * dash_1d_cov(s, total_perim, dash_len, period, seam_fused, end_phase);
    }
    if r_tr && pos.x >= mx1 - mr.y && pos.y <= my0 + mr.y {
        let s = s_tr + mr.y * atan2(pos.x - (mx1 - mr.y), (my0 + mr.y) - pos.y);
        return cov_ring * dash_1d_cov(s, total_perim, dash_len, period, seam_fused, end_phase);
    }
    if r_br && pos.x >= mx1 - mr.z && pos.y >= my1 - mr.z {
        let s = s_br + mr.z * atan2(pos.y - (my1 - mr.z), pos.x - (mx1 - mr.z));
        return cov_ring * dash_1d_cov(s, total_perim, dash_len, period, seam_fused, end_phase);
    }
    if r_bl && pos.x <= mx0 + mr.w && pos.y >= my1 - mr.w {
        let s = s_bl + mr.w * atan2((mx0 + mr.w) - pos.x, pos.y - (my1 - mr.w));
        return cov_ring * dash_1d_cov(s, total_perim, dash_len, period, seam_fused, end_phase);
    }

    // 2. 四条正交直边及尖角区域的精确 2D 容斥面积（CPU 侧已保证 `ow, oh >= 2w` 且圆角满足 `mr >= half`，
    //    故对边条带互不相交、圆角邻边在圆角区域互不重叠，仅尖角存在单组正交交集）。
    let px0 = max(pos.x - 0.5, max(bounds.x, clip_rect.x));
    let px1 = min(pos.x + 0.5, min(bounds.z, clip_rect.z));
    let py0 = max(pos.y - 0.5, max(bounds.y, clip_rect.y));
    let py1 = min(pos.y + 0.5, min(bounds.w, clip_rect.w));
    if px1 <= px0 || py1 <= py0 {
        return 0.0;
    }

    let miter_tl = !r_tl && seam_fused;
    let miter_tr = !r_tr && corner_dash_crosses(s_tr, period, dash_len);
    let miter_br = !r_br && corner_dash_crosses(s_br, period, dash_len);
    let miter_bl = !r_bl && corner_dash_crosses(s_bl, period, dash_len);

    let top_y0 = max(py0, bounds.y);
    let top_y1 = min(py1, bounds.y + w);
    let hy_top = max(top_y1 - top_y0, 0.0);

    let bot_y0 = max(py0, bounds.w - w);
    let bot_y1 = min(py1, bounds.w);
    let hy_bot = max(bot_y1 - bot_y0, 0.0);

    let lft_x0 = max(px0, bounds.x);
    let lft_x1 = min(px1, bounds.x + w);
    let vx_lft = max(lft_x1 - lft_x0, 0.0);

    let rgt_x0 = max(px0, bounds.z - w);
    let rgt_x1 = min(px1, bounds.z);
    let vx_rgt = max(rgt_x1 - rgt_x0, 0.0);

    let top_ox = mx0 + mr.x;
    let rgt_oy = my0 + mr.y;
    let bot_ox = mx1 - mr.z;
    let lft_oy = my1 - mr.w;

    var area = 0.0;
    if hy_top > 0.0 {
        let hx = straight_edge_dash_len_1d(
            px0 - top_ox,
            px1 - top_ox,
            l_top,
            0.0,
            r_tl,
            r_tr,
            miter_tl,
            miter_tr,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        area = area + hx * hy_top;
    }
    if hy_bot > 0.0 {
        let hx = straight_edge_dash_len_1d(
            bot_ox - px1,
            bot_ox - px0,
            l_bot,
            s_bot,
            r_br,
            r_bl,
            miter_br,
            miter_bl,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        area = area + hx * hy_bot;
    }
    if vx_lft > 0.0 {
        let vy = straight_edge_dash_len_1d(
            lft_oy - py1,
            lft_oy - py0,
            l_left,
            s_left,
            r_bl,
            r_tl,
            miter_bl,
            miter_tl,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        area = area + vx_lft * vy;
    }
    if vx_rgt > 0.0 {
        let vy = straight_edge_dash_len_1d(
            py0 - rgt_oy,
            py1 - rgt_oy,
            l_right,
            s_right,
            r_tr,
            r_br,
            miter_tr,
            miter_br,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        area = area + vx_rgt * vy;
    }

    if hy_top > 0.0 && vx_lft > 0.0 {
        let ox = straight_edge_dash_len_1d(
            lft_x0 - top_ox,
            lft_x1 - top_ox,
            l_top,
            0.0,
            r_tl,
            r_tr,
            miter_tl,
            miter_tr,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        let oy = straight_edge_dash_len_1d(
            lft_oy - top_y1,
            lft_oy - top_y0,
            l_left,
            s_left,
            r_bl,
            r_tl,
            miter_bl,
            miter_tl,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        area = area - ox * oy;
    }
    if hy_top > 0.0 && vx_rgt > 0.0 {
        let ox = straight_edge_dash_len_1d(
            rgt_x0 - top_ox,
            rgt_x1 - top_ox,
            l_top,
            0.0,
            r_tl,
            r_tr,
            miter_tl,
            miter_tr,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        let oy = straight_edge_dash_len_1d(
            top_y0 - rgt_oy,
            top_y1 - rgt_oy,
            l_right,
            s_right,
            r_tr,
            r_br,
            miter_tr,
            miter_br,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        area = area - ox * oy;
    }
    if hy_bot > 0.0 && vx_lft > 0.0 {
        let ox = straight_edge_dash_len_1d(
            bot_ox - lft_x1,
            bot_ox - lft_x0,
            l_bot,
            s_bot,
            r_br,
            r_bl,
            miter_br,
            miter_bl,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        let oy = straight_edge_dash_len_1d(
            lft_oy - bot_y1,
            lft_oy - bot_y0,
            l_left,
            s_left,
            r_bl,
            r_tl,
            miter_bl,
            miter_tl,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        area = area - ox * oy;
    }
    if hy_bot > 0.0 && vx_rgt > 0.0 {
        let ox = straight_edge_dash_len_1d(
            bot_ox - rgt_x1,
            bot_ox - rgt_x0,
            l_bot,
            s_bot,
            r_br,
            r_bl,
            miter_br,
            miter_bl,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        let oy = straight_edge_dash_len_1d(
            bot_y0 - rgt_oy,
            bot_y1 - rgt_oy,
            l_right,
            s_right,
            r_tr,
            r_br,
            miter_tr,
            miter_br,
            half,
            total_perim,
            dash_len,
            period,
            seam_fused,
            end_phase,
        );
        area = area - ox * oy;
    }

    return clamp(area, 0.0, cov_ring);
}

@fragment
fn fs_quad(in: QuadVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let cov_outer = shape_coverage_clipped(pos, in.bounds, in.clip_rect, in.radii);
    if cov_outer <= 0.0 {
        discard;
    }

    let mode = in.extra.x;
    // Mode 2.0: 2-stop sRGB 预乘线性渐变。
    if mode > 1.5 && mode < 2.5 {
        let t = clamp(dot(pos, in.extra.yz) - in.extra.w, 0.0, 1.0);
        let c0_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);
        let c1_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
        return mix(c0_pm, c1_pm, t) * cov_outer;
    }

    let bw = in.border_widths;
    let has_border = (bw.x + bw.y + bw.z + bw.w) > 0.0 && in.border_or_bg2.a > 0.0;
    let bg_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);

    if !has_border {
        return bg_pm * cov_outer;
    }

    // `bw = [top, right, bottom, left]`；逐角内角半径严格遵循 CSS `max(0, r - w)` + 叠角等比缩减，
    // 再用 `inner_clip = in.clip_rect ∩ inner_rect` 求精确交集 `outer ∩ inner`（分数 DPI 下亦零误差）。
    let inner_rect = vec4<f32>(
        in.bounds.x + bw.w,
        in.bounds.y + bw.x,
        in.bounds.z - bw.y,
        in.bounds.w - bw.z,
    );
    let iw = max(inner_rect.z - inner_rect.x, 0.0);
    let ih = max(inner_rect.w - inner_rect.y, 0.0);
    var inner_radii = max(in.radii - vec4<f32>(bw.x, bw.x, bw.z, bw.z), vec4<f32>(0.0));
    let sum_top = inner_radii.x + inner_radii.y;
    let sum_bot = inner_radii.w + inner_radii.z;
    let sum_lft = inner_radii.x + inner_radii.w;
    let sum_rgt = inner_radii.y + inner_radii.z;
    let f_top = select(1.0, iw / sum_top, sum_top > 0.0);
    let f_bot = select(1.0, iw / sum_bot, sum_bot > 0.0);
    let f_lft = select(1.0, ih / sum_lft, sum_lft > 0.0);
    let f_rgt = select(1.0, ih / sum_rgt, sum_rgt > 0.0);
    inner_radii = inner_radii * clamp(min(min(f_top, f_bot), min(f_lft, f_rgt)), 0.0, 1.0);
    let inner_clip = vec4<f32>(
        max(in.clip_rect.x, inner_rect.x),
        max(in.clip_rect.y, inner_rect.y),
        min(in.clip_rect.z, inner_rect.z),
        min(in.clip_rect.w, inner_rect.w),
    );
    let cov_outer_in_inner = shape_coverage_clipped(pos, in.bounds, inner_clip, in.radii);
    let cov_inner = min(
        shape_coverage_clipped(pos, inner_rect, in.clip_rect, inner_radii),
        cov_outer_in_inner,
    );
    let cov_ring = clamp(cov_outer - cov_inner, 0.0, 1.0);

    // 三块严格互不相交区域（`outer = bd ⊔ gap ⊔ inner`）：
    // - Mode 0.0 / 3.0（`border-box`）：边框叠于背景之上，间断与内盒露出纯背景；
    // - Mode 1.0 / 4.0（`padding-box`）：边框区与间断不绘制背景，仅内盒保留背景。
    let bd_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
    var cov_bd = cov_ring;
    if mode > 2.5 && cov_ring > 0.0 {
        cov_bd = dashed_border_coverage(pos, in.bounds, in.clip_rect, in.radii, bw.x, cov_ring);
    }
    let is_padding_box = (mode > 0.5 && mode < 1.5) || mode > 3.5;
    if is_padding_box {
        return bd_pm * cov_bd + bg_pm * cov_inner;
    }
    return bd_pm * cov_bd + bg_pm * (cov_outer - bd_pm.a * cov_bd);
}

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

// 精确闭式 1D 闭合环虚线像素覆盖率：对 `[s - 0.5, s + 0.5]` 枚举至多 3 段相邻虚线
// 并在 `0 / total_perim` 处按闭合环语义精确回绕，兼容任意 `w >= 0.3`（含极短 `seam_fused` 缝）。
fn dash_1d_cov(
    s_val: f32,
    total_perim: f32,
    dash_len: f32,
    period: f32,
    seam_fused: bool,
    end_phase: f32,
) -> f32 {
    let s = clamp(s_val, 0.0, total_perim);
    let q0 = s - 0.5;
    let q1 = s + 0.5;
    let k0 = floor(s / period);
    var acc = 0.0;
    // 用 uniform 上界阻止 FXC 静态循环展开膨胀编译耗时；`u_vp.params.x` 恒为 16 ≥ 3。
    let dk_n = i32(min(3u, u_vp.params.x));
    for (var di: i32 = 0; di < dk_n; di = di + 1) {
        let dk = di - 1;
        let k = k0 + f32(dk);
        let k_start = k * period;
        if k < 0.0 {
            if k > -1.5 {
                let s_last = floor(max(total_perim - 1e-4, 0.0) / period) * period;
                if !seam_fused {
                    let a = s_last - total_perim;
                    let b = min(s_last + dash_len, total_perim) - total_perim;
                    acc = acc + max(min(q1, b) - max(q0, a), 0.0);
                } else {
                    // `seam_fused` 时尾段与 `k = 0` 合并（由 `k = 0` 扩展至 `-end_phase`），
                    // 仅需补检查再前一段 `s_last - period` 以精确处理 `w >= 0.3` 极窄周期。
                    let s_prev = s_last - period;
                    if s_prev >= -1e-4 {
                        let a = s_prev - total_perim;
                        let b = (s_prev + dash_len) - total_perim;
                        acc = acc + max(min(q1, b) - max(q0, a), 0.0);
                    }
                }
            }
            continue;
        }
        if k_start >= total_perim - 1e-4 {
            if k_start < total_perim + period - 1e-4 && !seam_fused {
                acc = acc + max(min(q1, total_perim + dash_len) - max(q0, total_perim), 0.0);
            }
            continue;
        }
        var a = k_start;
        var b = min(k_start + dash_len, total_perim);
        if seam_fused && k < 0.5 {
            a = -end_phase;
        }
        if seam_fused && b >= total_perim - 1e-4 {
            b = total_perim + dash_len;
        }
        acc = acc + max(min(q1, b) - max(q0, a), 0.0);
    }
    return clamp(acc, 0.0, 1.0);
}

fn safe_atan2(dy: f32, dx: f32) -> f32 {
    return select(atan2(dy, dx), 0.7853981634, abs(dx) <= 1e-6 && abs(dy) <= 1e-6);
}

fn rect_overlap_area(
    px0: f32,
    px1: f32,
    py0: f32,
    py1: f32,
    rx0: f32,
    rx1: f32,
    ry0: f32,
    ry1: f32,
) -> f32 {
    let w = max(min(px1, rx1) - max(px0, rx0), 0.0);
    let h = max(min(py1, ry1) - max(py0, ry0), 0.0);
    return w * h;
}

fn corner_dash_crosses(s_corner: f32, period: f32, dash_len: f32) -> bool {
    let ph = s_corner - floor(s_corner / period) * period;
    return ph > 1e-4 && ph < dash_len - 1e-4;
}

// 计算 1D 查询区间 `[u_lo, u_hi]` 与单条直边虚线集合的交集总长度（精确闭式，O(1) 至多 3 段）：
// 尖角直边严格以 `Cap::Butt` 截断于 `[0, edge_len]`（外角斜切方块由调用方按严格互不相交的
// `half × half` 外象限单独累加，绝不向邻边内侧溢出）；圆角切点沿切线平滑跨越 0.5px 抗锯齿带宽。
fn straight_edge_dash_len_1d(
    u_lo: f32,
    u_hi: f32,
    edge_len: f32,
    s_edge_start: f32,
    start_is_rounded: bool,
    end_is_rounded: bool,
    total_perim: f32,
    dash_len: f32,
    period: f32,
    seam_fused: bool,
    end_phase: f32,
) -> f32 {
    if u_hi <= u_lo {
        return 0.0;
    }
    let dom_lo = select(0.0, -0.5, start_is_rounded);
    let dom_hi = select(edge_len, edge_len + 0.5, end_is_rounded);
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
    let dk_n = i32(min(3u, u_vp.params.x));

    for (var di: i32 = 0; di < dk_n; di = di + 1) {
        let dk = di - 1;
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
// - 圆角弧象限采用闭区间 + 径向环带门控 + `safe_atan2` 划分（消除奇数直径切线空洞与 `atan2(0,0)`）；
// - 直边采用四条带容斥定理 `Area(H ∪ V) = A(H) + A(V) - A(H ∩ V)`，尖角斜切单独累加与直边严格互不相交的
//   外角 `half × half` 方块，杜绝分数 DPI 二次衰减、端帽双重抗锯齿、邻边溢出与外角斜切变暗。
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

    // 1. 圆角弧象限（闭区间 + 径向环带下界 + `safe_atan2`，单次调用 `dash_1d_cov` 防 FXC 多重内联）。
    var in_arc = false;
    var arc_s = 0.0;
    if r_tl && pos.x <= mx0 + mr.x && pos.y <= my0 + mr.x {
        let dx = (mx0 + mr.x) - pos.x;
        let dy = (my0 + mr.x) - pos.y;
        let r_min = max(mr.x - half - 0.75, 0.0);
        if dx * dx + dy * dy >= r_min * r_min {
            arc_s = s_tl + mr.x * safe_atan2(dy, dx);
            in_arc = true;
        }
    }
    if !in_arc && r_tr && pos.x >= mx1 - mr.y && pos.y <= my0 + mr.y {
        let dx = pos.x - (mx1 - mr.y);
        let dy = (my0 + mr.y) - pos.y;
        let r_min = max(mr.y - half - 0.75, 0.0);
        if dx * dx + dy * dy >= r_min * r_min {
            arc_s = s_tr + mr.y * safe_atan2(dx, dy);
            in_arc = true;
        }
    }
    if !in_arc && r_br && pos.x >= mx1 - mr.z && pos.y >= my1 - mr.z {
        let dx = pos.x - (mx1 - mr.z);
        let dy = pos.y - (my1 - mr.z);
        let r_min = max(mr.z - half - 0.75, 0.0);
        if dx * dx + dy * dy >= r_min * r_min {
            arc_s = s_br + mr.z * safe_atan2(dy, dx);
            in_arc = true;
        }
    }
    if !in_arc && r_bl && pos.x <= mx0 + mr.w && pos.y >= my1 - mr.w {
        let dx = (mx0 + mr.w) - pos.x;
        let dy = pos.y - (my1 - mr.w);
        let r_min = max(mr.w - half - 0.75, 0.0);
        if dx * dx + dy * dy >= r_min * r_min {
            arc_s = s_bl + mr.w * safe_atan2(dx, dy);
            in_arc = true;
        }
    }
    if in_arc {
        return cov_ring * dash_1d_cov(arc_s, total_perim, dash_len, period, seam_fused, end_phase);
    }

    // 2. 四条正交直边及尖角区域的精确 2D 容斥面积（CPU 侧共享校验已保证 `ow, oh >= 2w`、
    //    `mr >= half` 与象限不相交，故对边条带互不重叠，四个外角斜切方块亦与全部 `[0, edge_len]` 条带严格互不相交）。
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

    // 合并全部 12 项容斥直边求值为单一非展开循环（仅 1 个 `straight_edge_dash_len_1d` 调用点），
    // 消除 FXC 12× 静态内联导致的 >2s 冷编译爆炸，数学上与展开式逐比特等价。
    let loop4 = min(4u, u_vp.params.x);
    let loop2 = min(2u, u_vp.params.x);
    var area = 0.0;
    for (var edge_idx: u32 = 0u; edge_idx < loop4; edge_idx = edge_idx + 1u) {
        var w_orth = 0.0;
        var u_lo = 0.0;
        var u_hi = 0.0;
        var elen = 0.0;
        var s_start = 0.0;
        var r_start = false;
        var r_end = false;
        if edge_idx == 0u {
            w_orth = hy_top;
            u_lo = px0 - top_ox;
            u_hi = px1 - top_ox;
            elen = l_top;
            s_start = 0.0;
            r_start = r_tl;
            r_end = r_tr;
        } else if edge_idx == 1u {
            w_orth = hy_bot;
            u_lo = bot_ox - px1;
            u_hi = bot_ox - px0;
            elen = l_bot;
            s_start = s_bot;
            r_start = r_br;
            r_end = r_bl;
        } else if edge_idx == 2u {
            w_orth = vx_lft;
            u_lo = lft_oy - py1;
            u_hi = lft_oy - py0;
            elen = l_left;
            s_start = s_left;
            r_start = r_bl;
            r_end = r_tl;
        } else {
            w_orth = vx_rgt;
            u_lo = py0 - rgt_oy;
            u_hi = py1 - rgt_oy;
            elen = l_right;
            s_start = s_right;
            r_start = r_tr;
            r_end = r_br;
        }
        if w_orth > 0.0 {
            let d = straight_edge_dash_len_1d(
                u_lo,
                u_hi,
                elen,
                s_start,
                r_start,
                r_end,
                total_perim,
                dash_len,
                period,
                seam_fused,
                end_phase,
            );
            area = area + d * w_orth;
        }
    }

    for (var c: u32 = 0u; c < loop4; c = c + 1u) {
        let is_bot = (c & 2u) != 0u;
        let is_rgt = (c & 1u) != 0u;
        let corner_active = select(hy_top, hy_bot, is_bot) > 0.0 && select(vx_lft, vx_rgt, is_rgt) > 0.0;
        if !corner_active {
            continue;
        }
        let cx0 = select(lft_x0, rgt_x0, is_rgt);
        let cx1 = select(lft_x1, rgt_x1, is_rgt);
        let cy0 = select(top_y0, bot_y0, is_bot);
        let cy1 = select(top_y1, bot_y1, is_bot);
        var ox = 0.0;
        var oy = 0.0;
        for (var axis: u32 = 0u; axis < loop2; axis = axis + 1u) {
            var u_lo = 0.0;
            var u_hi = 0.0;
            var elen = 0.0;
            var s_start = 0.0;
            var r_start = false;
            var r_end = false;
            if axis == 0u {
                if !is_bot {
                    u_lo = cx0 - top_ox;
                    u_hi = cx1 - top_ox;
                    elen = l_top;
                    s_start = 0.0;
                    r_start = r_tl;
                    r_end = r_tr;
                } else {
                    u_lo = bot_ox - cx1;
                    u_hi = bot_ox - cx0;
                    elen = l_bot;
                    s_start = s_bot;
                    r_start = r_br;
                    r_end = r_bl;
                }
            } else if !is_rgt {
                u_lo = lft_oy - cy1;
                u_hi = lft_oy - cy0;
                elen = l_left;
                s_start = s_left;
                r_start = r_bl;
                r_end = r_tl;
            } else {
                u_lo = cy0 - rgt_oy;
                u_hi = cy1 - rgt_oy;
                elen = l_right;
                s_start = s_right;
                r_start = r_tr;
                r_end = r_br;
            }
            let d = straight_edge_dash_len_1d(
                u_lo,
                u_hi,
                elen,
                s_start,
                r_start,
                r_end,
                total_perim,
                dash_len,
                period,
                seam_fused,
                end_phase,
            );
            if axis == 0u {
                ox = d;
            } else {
                oy = d;
            }
        }
        area = area - ox * oy;
    }

    // 四个尖角外侧 `half × half` 斜切方块与全部 `[0, edge_len]` 直边严格互不相交，直接累加面积。
    if miter_tl {
        area = area + rect_overlap_area(px0, px1, py0, py1, bounds.x, mx0, bounds.y, my0);
    }
    if miter_tr {
        area = area + rect_overlap_area(px0, px1, py0, py1, mx1, bounds.z, bounds.y, my0);
    }
    if miter_br {
        area = area + rect_overlap_area(px0, px1, py0, py1, mx1, bounds.z, my1, bounds.w);
    }
    if miter_bl {
        area = area + rect_overlap_area(px0, px1, py0, py1, bounds.x, mx0, my1, bounds.w);
    }

    return clamp(area, 0.0, cov_ring);
}

@fragment
fn fs_quad(in: QuadVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let clip_m = active_clip_mask_coverage(pos);
    if clip_m <= 0.0 {
        discard;
    }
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
        return mix(c0_pm, c1_pm, t) * (cov_outer * clip_m);
    }

    let bw = in.border_widths;
    let has_border = (bw.x + bw.y + bw.z + bw.w) > 0.0 && in.border_or_bg2.a > 0.0;
    let bg_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);

    if !has_border {
        return bg_pm * (cov_outer * clip_m);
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
        return (bd_pm * cov_bd + bg_pm * cov_inner) * clip_m;
    }
    return (bd_pm * cov_bd + bg_pm * (cov_outer - bd_pm.a * cov_bd)) * clip_m;
}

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

// 闭式等宽圆角矩形中线虚线覆盖率（严格对齐 `paint/border.rs`：`3w` 实段 / `2w` 间断，
// 自顶边左圆角终点起顺时针累计周长弧长）。
fn dashed_ring_coverage(pos: vec2<f32>, bounds: vec4<f32>, radii: vec4<f32>, w: f32) -> f32 {
    let half = 0.5 * w;
    let mx0 = bounds.x + half;
    let my0 = bounds.y + half;
    let mx1 = bounds.z - half;
    let my1 = bounds.w - half;
    let mw = max(mx1 - mx0, 0.0);
    let mh = max(my1 - my0, 0.0);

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
        return 1.0;
    }

    let period = 5.0 * w;
    let dash_len = 3.0 * w;
    let end_phase = total_perim - floor(total_perim / period) * period;
    let seam_fused = end_phase > 1e-4 && end_phase <= dash_len + 1e-4;

    // 尖角外侧象限遵循 `kurbo` `Join::Miter` 与 `Cap::Butt` 语义：
    // 若虚线实段跨越拐角（含闭合路径首尾融合拐角），整块外侧斜切拐角全额填充；若间断跨越则全额留空。
    if mr.x <= 1e-6 && pos.x < mx0 && pos.y < my0 {
        if seam_fused {
            return 1.0;
        }
        return clamp((pos.x - mx0) + 0.5, 0.0, 1.0);
    }
    if mr.y <= 1e-6 && pos.x > mx1 && pos.y < my0 {
        let ph_c = s_tr - floor(s_tr / period) * period;
        if ph_c > 1e-4 && ph_c < dash_len - 1e-4 {
            return 1.0;
        }
        if ph_c > dash_len + 1e-4 {
            return 0.0;
        }
        if ph_c <= 1e-4 {
            return clamp((pos.y - my0) + 0.5, 0.0, 1.0);
        }
        return clamp((mx1 - pos.x) + 0.5, 0.0, 1.0);
    }
    if mr.z <= 1e-6 && pos.x > mx1 && pos.y > my1 {
        let ph_c = s_br - floor(s_br / period) * period;
        if ph_c > 1e-4 && ph_c < dash_len - 1e-4 {
            return 1.0;
        }
        if ph_c > dash_len + 1e-4 {
            return 0.0;
        }
        if ph_c <= 1e-4 {
            return clamp((mx1 - pos.x) + 0.5, 0.0, 1.0);
        }
        return clamp((my1 - pos.y) + 0.5, 0.0, 1.0);
    }
    if mr.w <= 1e-6 && pos.x < mx0 && pos.y > my1 {
        let ph_c = s_bl - floor(s_bl / period) * period;
        if ph_c > 1e-4 && ph_c < dash_len - 1e-4 {
            return 1.0;
        }
        if ph_c > dash_len + 1e-4 {
            return 0.0;
        }
        if ph_c <= 1e-4 {
            return clamp((my1 - pos.y) + 0.5, 0.0, 1.0);
        }
        return clamp((pos.x - mx0) + 0.5, 0.0, 1.0);
    }

    var s = 0.0;
    if mr.x > 1e-6 && pos.x < mx0 + mr.x && pos.y < my0 + mr.x {
        let dx = (mx0 + mr.x) - pos.x;
        let dy = (my0 + mr.x) - pos.y;
        s = s_tl + mr.x * atan2(dy, dx);
    } else if mr.y > 1e-6 && pos.x > mx1 - mr.y && pos.y < my0 + mr.y {
        let dx = pos.x - (mx1 - mr.y);
        let dy = (my0 + mr.y) - pos.y;
        s = s_tr + mr.y * atan2(dx, dy);
    } else if mr.z > 1e-6 && pos.x > mx1 - mr.z && pos.y > my1 - mr.z {
        let dx = pos.x - (mx1 - mr.z);
        let dy = pos.y - (my1 - mr.z);
        s = s_br + mr.z * atan2(dy, dx);
    } else if mr.w > 1e-6 && pos.x < mx0 + mr.w && pos.y > my1 - mr.w {
        let dx = (mx0 + mr.w) - pos.x;
        let dy = pos.y - (my1 - mr.w);
        s = s_bl + mr.w * atan2(dx, dy);
    } else {
        let d_top = abs(pos.y - my0);
        let d_right = abs(pos.x - mx1);
        let d_bot = abs(pos.y - my1);
        let d_left = abs(pos.x - mx0);
        let min_d = min(min(d_top, d_right), min(d_bot, d_left));
        if d_top <= min_d {
            s = clamp(pos.x - (mx0 + mr.x), 0.0, l_top);
        } else if d_right <= min_d {
            s = s_right + clamp(pos.y - (my0 + mr.y), 0.0, l_right);
        } else if d_bot <= min_d {
            s = s_bot + clamp((mx1 - mr.z) - pos.x, 0.0, l_bot);
        } else {
            s = s_left + clamp((my1 - mr.w) - pos.y, 0.0, l_left);
        }
    }

    if seam_fused && (s < 0.5 || s > total_perim - 0.5) {
        return 1.0;
    }

    let phase = s - floor(s / period) * period;
    let cov = clamp(phase + 0.5, 0.0, 1.0)
        - clamp(phase - dash_len + 0.5, 0.0, 1.0)
        + clamp(phase - period + 0.5, 0.0, 1.0);
    return clamp(cov, 0.0, 1.0);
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

    // `bw = [top, right, bottom, left]`；逐角内角半径严格遵循 CSS `max(0, r - w)` + 叠角等比缩减
    // （CPU 侧保证每个非零圆角处相邻水平/垂直边宽相等，支持 `CardHeader.border-b`、`CardFooter.border-t`、`ButtonGroup`）。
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
    let cov_inner = shape_coverage_clipped(pos, inner_rect, in.clip_rect, inner_radii);
    let cov_ring = clamp(cov_outer - cov_inner, 0.0, 1.0);

    // `ring` 与 `inner` 在像素内严格互不相交（`outer = ring ⊔ inner`）：
    // Mode 0.0 / 3.0（`border-box`）环带内为边框叠在背景上，Mode 1.0 / 4.0（`padding-box`）环带内仅边框；
    // Mode 3.0 / 4.0 启用等宽圆角虚线（`3w` 实段 / `2w` 间断），间断处透出背景（border-box）或透明（padding-box）。
    var bd_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
    if mode > 2.5 && cov_ring > 0.0 {
        bd_pm = bd_pm * dashed_ring_coverage(pos, in.bounds, in.radii, bw.x);
    }
    let is_padding_box = (mode > 0.5 && mode < 1.5) || mode > 3.5;
    let ring_pm = select(bd_pm + bg_pm * (1.0 - bd_pm.a), bd_pm, is_padding_box);
    return ring_pm * cov_ring + bg_pm * cov_inner;
}

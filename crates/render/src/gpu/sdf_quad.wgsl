// ============================================================================
// Pipeline 1a: 实例化椭圆/凸超椭圆圆角矩形 + 实线边框 + 2-stop sRGB 线性渐变 + 共享 ClipChain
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
    @location(7) radii_y: vec4<f32>,
    // [clip_chain_start, clip_chain_count, pack_p(tl, tr), pack_p(br, bl)]
    @location(8) shape_clip: vec4<u32>,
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
    @location(7) radii_y: vec4<f32>,
    @interpolate(flat)
    @location(8) shape_clip: vec4<u32>,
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
    out.radii_y = in.radii_y;
    out.shape_clip = in.shape_clip;
    return out;
}

@fragment
fn fs_quad(in: QuadVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let clip_m = active_clip_mask_coverage(pos);
    if clip_m <= 0.0 {
        discard;
    }
    let corner_p = unpack_corner_p(in.shape_clip.zw);
    let cc_start = in.shape_clip.x;
    let cc_count = in.shape_clip.y;
    let cov_outer = shape_coverage_with_clip_chain(
        pos,
        in.bounds,
        in.clip_rect,
        in.radii,
        in.radii_y,
        corner_p,
        cc_start,
        cc_count,
    );
    if cov_outer <= 0.0 {
        discard;
    }

    let mode = in.extra.x;
    // Mode 2.0: 2-stop sRGB 预乘线性渐变（遵循 CSS `in srgb` 先在预乘 sRGB 插值，FP16 目标再经 IEC 61966-2-1
    // 解码为线性光强以与 Tier-1 严格一致；8-bit 目标对平滑内部像素施加时域稳定 IGN TPDF 抖动，排除常量渐变与细边）。
    // 离屏不透明度槽位通过未使用的 `in.border_widths.xy` 携带 `[-dx, -dy]`，使抖动相位严格锁定于场景空间。
    if mode > 1.5 && mode < 2.5 {
        let t = clamp(dot(pos, in.extra.yz) - in.extra.w, 0.0, 1.0);
        let c0_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);
        let c1_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
        let grad_srgb = mix(c0_pm, c1_pm, t);
        let grad_pm = select(
            grad_srgb,
            premul_srgb_to_linear(grad_srgb),
            target_is_linear_fp16(),
        );
        let eff_cov = cov_outer * clip_m;
        let is_varying = any(abs(c1_pm - c0_pm) > vec4<f32>(1e-4));
        let scene_px = pos + u_vp.origin_clip_offset.xy + in.border_widths.xy;
        let dithered = select(
            grad_pm,
            apply_gradient_tpdf_dither(grad_pm, scene_px, eff_cov),
            is_varying,
        );
        return dithered * eff_cov;
    }

    let bw = in.border_widths;
    let has_border = (bw.x + bw.y + bw.z + bw.w) > 0.0 && in.border_or_bg2.a > 0.0;
    let bg_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);

    if !has_border {
        return bg_pm * (cov_outer * clip_m);
    }

    // `bw = [top, right, bottom, left]`；独立按 X/Y 轴与 `corner-shape` 法向缩减系数扣减内角椭圆半径，
    // 按 CSS 零轴归一规则（任一轴归零则整角直角）+ 叠角等比缩减，再求精确交集 `inner ∩ outer ∩ ClipChain`。
    let inner_rect = vec4<f32>(
        in.bounds.x + bw.w,
        in.bounds.y + bw.x,
        in.bounds.z - bw.y,
        in.bounds.w - bw.z,
    );
    let iw = max(inner_rect.z - inner_rect.x, 0.0);
    let ih = max(inner_rect.w - inner_rect.y, 0.0);
    let fac = vec4<f32>(
        corner_inset_radius_factor(corner_p.x),
        corner_inset_radius_factor(corner_p.y),
        corner_inset_radius_factor(corner_p.z),
        corner_inset_radius_factor(corner_p.w),
    );
    var inner_rx = max(in.radii - vec4<f32>(bw.w, bw.y, bw.y, bw.w) * fac, vec4<f32>(0.0));
    var inner_ry = max(in.radii_y - vec4<f32>(bw.x, bw.x, bw.z, bw.z) * fac, vec4<f32>(0.0));
    let keep = (inner_rx > vec4<f32>(1e-6)) & (inner_ry > vec4<f32>(1e-6));
    inner_rx = select(vec4<f32>(0.0), inner_rx, keep);
    inner_ry = select(vec4<f32>(0.0), inner_ry, keep);

    let sum_top = inner_rx.x + inner_rx.y;
    let sum_bot = inner_rx.w + inner_rx.z;
    let sum_lft = inner_ry.x + inner_ry.w;
    let sum_rgt = inner_ry.y + inner_ry.z;
    let f_top = select(1.0, iw / sum_top, sum_top > 0.0);
    let f_bot = select(1.0, iw / sum_bot, sum_bot > 0.0);
    let f_lft = select(1.0, ih / sum_lft, sum_lft > 0.0);
    let f_rgt = select(1.0, ih / sum_rgt, sum_rgt > 0.0);
    let f = clamp(min(min(f_top, f_bot), min(f_lft, f_rgt)), 0.0, 1.0);
    inner_rx = inner_rx * f;
    inner_ry = inner_ry * f;

    let cov_inner = inner_coverage_with_clip_chain(
        pos,
        in.bounds,
        inner_rect,
        in.clip_rect,
        in.radii,
        in.radii_y,
        inner_rx,
        inner_ry,
        corner_p,
        cc_start,
        cc_count,
    );
    let cov_ring = clamp(cov_outer - cov_inner, 0.0, 1.0);

    // Mode 0.0（`border-box`）：边框叠于背景之上；Mode 1.0（`padding-box`）：仅内盒保留背景。
    let bd_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
    if mode > 0.5 && mode < 1.5 {
        return (bd_pm * cov_ring + bg_pm * cov_inner) * clip_m;
    }
    return (bd_pm * cov_ring + bg_pm * (cov_outer - bd_pm.a * cov_ring)) * clip_m;
}

// ============================================================================
// Pipeline 4 (Lazy): 偏移圆角锐利外阴影精确集合差（零数组、自适应轴 16 段 GL2 扫描线求积）
// ============================================================================

struct ShadowVsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) shadow_bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) cutout_bounds: vec4<f32>,
    @location(3) cutout_radii: vec4<f32>,
    @location(4) color: vec4<f32>,
    // [sigma, pad_px, flags, 0.0]
    @location(5) params: vec4<f32>,
    @location(6) shadow_radii: vec4<f32>,
    @location(7) clip_chain: vec4<u32>,
};

struct ShadowVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) shadow_bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) cutout_bounds: vec4<f32>,
    @location(3) cutout_radii: vec4<f32>,
    @location(4) color: vec4<f32>,
    @location(5) params: vec4<f32>,
    @location(6) shadow_radii: vec4<f32>,
    @interpolate(flat)
    @location(7) clip_chain: vec4<u32>,
};

@vertex
fn vs_shadow(in: ShadowVsIn) -> ShadowVsOut {
    let pad = in.params.y;
    let x0 = max(floor(in.shadow_bounds.x - pad), floor(in.clip_rect.x)) - 1.0;
    let y0 = max(floor(in.shadow_bounds.y - pad), floor(in.clip_rect.y)) - 1.0;
    let x1 = min(ceil(in.shadow_bounds.z + pad), ceil(in.clip_rect.z)) + 1.0;
    let y1 = min(ceil(in.shadow_bounds.w + pad), ceil(in.clip_rect.w)) + 1.0;

    var out: ShadowVsOut;
    if x1 <= x0 || y1 <= y0 {
        out.position = vec4<f32>(-2.0, -2.0, 0.0, 1.0);
    } else {
        let u = f32(in.vi & 1u);
        let v = f32((in.vi >> 1u) & 1u);
        let px = vec2<f32>(mix(x0, x1, u), mix(y0, y1, v));
        out.position = px_to_ndc(px);
    }
    out.shadow_bounds = in.shadow_bounds;
    out.clip_rect = in.clip_rect;
    out.cutout_bounds = in.cutout_bounds;
    out.cutout_radii = in.cutout_radii;
    out.color = in.color;
    out.params = in.params;
    out.shadow_radii = in.shadow_radii;
    out.clip_chain = in.clip_chain;
    return out;
}

// 有理化圆弧内缩 `r - sqrt(r^2 - d^2) = d^2 / (r + sqrt((r-d)(r+d)))`，大半径零抵消。
fn arc_inset(r: f32, d: f32) -> f32 {
    let ad = min(abs(d), r);
    let root = sqrt(max((r - ad) * (r + ad), 0.0));
    return (ad * ad) / max(r + root, 1e-6);
}

fn rounded_scanline_interval_exact(
    y: f32,
    xlo: f32,
    xhi: f32,
    rect: vec4<f32>,
    radii: vec4<f32>,
) -> vec2<f32> {
    if y < rect.y || y > rect.w {
        return vec2<f32>(xlo, xlo);
    }
    var lx = xlo;
    var rx = xhi;
    if radii.x > 1e-6 && y < rect.y + radii.x {
        lx = max(lx, rect.x + arc_inset(radii.x, rect.y + radii.x - y));
    }
    if radii.w > 1e-6 && y > rect.w - radii.w {
        lx = max(lx, rect.x + arc_inset(radii.w, y - (rect.w - radii.w)));
    }
    if radii.y > 1e-6 && y < rect.y + radii.y {
        rx = min(rx, rect.z - arc_inset(radii.y, rect.y + radii.y - y));
    }
    if radii.z > 1e-6 && y > rect.w - radii.z {
        rx = min(rx, rect.z - arc_inset(radii.z, y - (rect.w - radii.z)));
    }
    return vec2<f32>(lx, rx);
}

fn diff_scanline_width_exact(
    y: f32,
    sx0: f32,
    sx1: f32,
    s_rect: vec4<f32>,
    s_radii: vec4<f32>,
    cx0: f32,
    cx1: f32,
    c_rect: vec4<f32>,
    c_radii: vec4<f32>,
    transposed: bool,
    cc_start: u32,
    cc_count: u32,
) -> f32 {
    var s_iv = rounded_scanline_interval_exact(y, sx0, sx1, s_rect, s_radii);
    if s_iv.y <= s_iv.x {
        return 0.0;
    }
    let count = min(cc_count, 8u);
    for (var ci = 0u; ci < count; ci = ci + 1u) {
        let base = (cc_start + ci) * 4u;
        var cr = clip_chain_nodes[base];
        var crx = clip_chain_nodes[base + 1u];
        var cry = clip_chain_nodes[base + 2u];
        var ccp = clip_chain_nodes[base + 3u];
        if transposed {
            cr = cr.yxwz;
            let tr_x = cry.xwzy;
            let tr_y = crx.xwzy;
            crx = tr_x;
            cry = tr_y;
            ccp = ccp.xwzy;
        }
        s_iv = se_scanline_x_interval(y, s_iv.x, s_iv.y, cr, crx, cry, ccp);
        if s_iv.y <= s_iv.x {
            return 0.0;
        }
    }
    let c_iv = rounded_scanline_interval_exact(y, cx0, cx1, c_rect, c_radii);
    let ov = select(0.0, max(min(s_iv.y, c_iv.y) - max(s_iv.x, c_iv.x), 0.0), c_iv.y > c_iv.x);
    return max((s_iv.y - s_iv.x) - ov, 0.0);
}

@fragment
fn fs_shadow_sharp_offset(in: ShadowVsOut) -> @location(0) vec4<f32> {
    var pos = in.position.xy;
    var s_rect = in.shadow_bounds;
    var c_rect = in.cutout_bounds;
    var clip_rect = in.clip_rect;
    var s_radii = in.shadow_radii;
    var c_radii = in.cutout_radii;

    if s_rect.z <= s_rect.x || s_rect.w <= s_rect.y {
        discard;
    }

    let orig_pos = in.position.xy;
    let cc_start = in.clip_chain.x;
    let cc_count = in.clip_chain.y;

    // 综合阴影外盒、挖空盒与全部活跃 `ClipChain` 节点实际切过像素的曲边，选取最陡切线对应的扫描轴；
    // 像素未切过任何曲边时回退至距直边最近轴向的 `min_dy < min_dx`。
    let has_cut_orig = c_rect.z > c_rect.x && c_rect.w > c_rect.y;
    var best_axis = shape_touching_axis_hint(
        orig_pos,
        s_rect,
        s_radii,
        s_radii,
        vec4<f32>(2.0),
    );
    if has_cut_orig {
        let ch = shape_touching_axis_hint(
            orig_pos,
            c_rect,
            c_radii,
            c_radii,
            vec4<f32>(2.0),
        );
        if ch.x < best_axis.x {
            best_axis = ch;
        }
    }
    let cc_n = min(cc_count, 8u);
    for (var ci = 0u; ci < cc_n; ci = ci + 1u) {
        let base = (cc_start + ci) * 4u;
        let ch = shape_touching_axis_hint(
            orig_pos,
            clip_chain_nodes[base],
            clip_chain_nodes[base + 1u],
            clip_chain_nodes[base + 2u],
            clip_chain_nodes[base + 3u],
        );
        if ch.x < best_axis.x {
            best_axis = ch;
        }
    }
    let min_dx = min(
        min(abs(pos.x - s_rect.x), abs(pos.x - s_rect.z)),
        min(abs(pos.x - c_rect.x), abs(pos.x - c_rect.z)),
    );
    let min_dy = min(
        min(abs(pos.y - s_rect.y), abs(pos.y - s_rect.w)),
        min(abs(pos.y - c_rect.y), abs(pos.y - c_rect.w)),
    );
    let transposed = select((min_dy < min_dx), (best_axis.y > 0.5), (best_axis.x < 1.5));
    if transposed {
        pos = pos.yx;
        s_rect = s_rect.yxwz;
        c_rect = c_rect.yxwz;
        clip_rect = clip_rect.yxwz;
        s_radii = s_radii.xwzy;
        c_radii = c_radii.xwzy;
    }

    let sx0 = max(pos.x - 0.5, max(s_rect.x, clip_rect.x));
    let sx1 = min(pos.x + 0.5, min(s_rect.z, clip_rect.z));
    let sy0 = max(pos.y - 0.5, max(s_rect.y, clip_rect.y));
    let sy1 = min(pos.y + 0.5, min(s_rect.w, clip_rect.w));
    if sx1 <= sx0 || sy1 <= sy0 {
        discard;
    }

    let has_cut = c_rect.z > c_rect.x && c_rect.w > c_rect.y;
    let cx0 = select(sx0, max(sx0, c_rect.x), has_cut);
    let cx1 = select(sx0, min(sx1, c_rect.z), has_cut);
    let cy0 = select(sy0, max(sy0, c_rect.y), has_cut);
    let cy1 = select(sy0, min(sy1, c_rect.w), has_cut);
    if !(has_cut && cx1 > cx0 && cy1 > cy0) {
        let cov = shape_coverage_with_clip_chain(
            orig_pos,
            in.shadow_bounds,
            in.clip_rect,
            in.shadow_radii,
            in.shadow_radii,
            vec4<f32>(2.0),
            cc_start,
            cc_count,
        );
        let alpha = cov * active_clip_mask_coverage(orig_pos) * in.color.a;
        if alpha <= 0.0 {
            discard;
        }
        return vec4<f32>(in.color.rgb * alpha, alpha);
    }

    // 无 `ClipChain` 时上下非 cutout 带走闭式 `shape_box_area`；含 `ClipChain` 时全 `[sy0, sy1]` 统一扫描求交。
    var area = 0.0;
    var scan_y0 = cy0;
    var scan_y1 = cy1;
    if cc_count == 0u {
        if cy0 > sy0 {
            area = area + shape_box_area(sx0, sx1, sy0, cy0, s_rect, s_radii);
        }
        if sy1 > cy1 {
            area = area + shape_box_area(sx0, sx1, cy1, sy1, s_rect, s_radii);
        }
    } else {
        scan_y0 = sy0;
        scan_y1 = sy1;
    }

    let steps = max(u_vp.params.x, 1u);
    let h = (scan_y1 - scan_y0) / f32(steps);
    let half_h = 0.5 * h;
    let gl_off = 0.28867513 * h;
    var mid_area = 0.0;
    for (var i: u32 = 0u; i < steps; i = i + 1u) {
        let yc = scan_y0 + (f32(i) + 0.5) * h;
        let w0 = diff_scanline_width_exact(
            yc - gl_off, sx0, sx1, s_rect, s_radii, cx0, cx1, c_rect, c_radii, transposed, cc_start, cc_count,
        );
        let w1 = diff_scanline_width_exact(
            yc + gl_off, sx0, sx1, s_rect, s_radii, cx0, cx1, c_rect, c_radii, transposed, cc_start, cc_count,
        );
        mid_area = mid_area + (w0 + w1) * half_h;
    }
    area = clamp(area + mid_area, 0.0, 1.0);

    let alpha = area * active_clip_mask_coverage(orig_pos) * in.color.a;
    if alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * alpha, alpha);
}

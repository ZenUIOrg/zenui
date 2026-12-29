// ============================================================================
// Pipeline 1b (Lazy): 仿射旋转/斜切/镜像椭圆与凸超椭圆圆角矩形管线（支持实线边框、2-stop 渐变与 ClipChain）
//
// 算法设计（经离线误差表验证）：
// - 像素盒 `[pos - 0.5, pos + 0.5]` 经逆矩阵精确映射为局部平行四边形 `c + s*hx + t*hy (s, t ∈ [-1, 1])`；
// - 内部像素与未触及圆角的直边像素及全 `bevel (p=1)` 像素执行精确凸多边形半平面裁剪（0.0000 LSB）；
// - 触及圆弧/椭圆/超椭圆角的像素按最近角法向自适应选择无奇点扫描轴并执行 4-panel 复合 GL4（16 精确 1D 切片）。
// ============================================================================

struct AffineQuadVsIn {
    @builtin(vertex_index) vi: u32,
    // [local_w, local_h, mode (0=border-box, 1=padding-box, 2=2-stop grad), grad_s0]
    @location(0) local_size_mode: vec4<f32>,
    // 物理屏幕轴对齐裁剪盒 [cx0, cy0, cx1, cy1]
    @location(1) clip_rect: vec4<f32>,
    // 屏幕 -> 局部逆仿射：[inv_tx, inv_ty, inv_dx.x, inv_dx.y]
    @location(2) inv_origin_dx: vec4<f32>,
    // [inv_dy.x, inv_dy.y, grad_gx, grad_gy]
    @location(3) inv_dy_grad: vec4<f32>,
    // 局部四角水平半径 [tl, tr, br, bl]
    @location(4) radii_x: vec4<f32>,
    // 局部四角垂直半径 [tl, tr, br, bl]
    @location(5) radii_y: vec4<f32>,
    // 局部边框宽度 [top, right, bottom, left]（Mode 2.0 时 `.xy` 存 `[-dx, -dy]` 场景空间抖动偏移）
    @location(6) border_widths: vec4<f32>,
    @location(7) bg_color: vec4<f32>,
    @location(8) border_or_bg2: vec4<f32>,
    // [clip_chain_start, clip_chain_count, pack_p(tl, tr), pack_p(br, bl)]
    @location(9) shape_clip: vec4<u32>,
};

struct AffineQuadVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_size_mode: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) inv_origin_dx: vec4<f32>,
    @location(3) inv_dy_grad: vec4<f32>,
    @location(4) radii_x: vec4<f32>,
    @location(5) radii_y: vec4<f32>,
    @location(6) border_widths: vec4<f32>,
    @location(7) bg_color: vec4<f32>,
    @location(8) border_or_bg2: vec4<f32>,
    @interpolate(flat)
    @location(9) shape_clip: vec4<u32>,
};

@vertex
fn vs_quad_affine(in: AffineQuadVsIn) -> AffineQuadVsOut {
    let lw = in.local_size_mode.x;
    let lh = in.local_size_mode.y;
    let inv_t = in.inv_origin_dx.xy;
    let dx = in.inv_origin_dx.zw;
    let dy = in.inv_dy_grad.xy;
    let det = dx.x * dy.y - dx.y * dy.x;

    var out: AffineQuadVsOut;
    if abs(det) <= 1e-12 || lw <= 0.0 || lh <= 0.0 {
        out.position = vec4<f32>(-2.0, -2.0, 0.0, 1.0);
    } else {
        // 求正变换 `M = inv(inv_M)` 将局部四角映射回物理屏幕，紧包后与 `clip_rect` 求交并外扩 1px。
        // `inv_M = [[dx.x, dy.x], [dx.y, dy.y]]` -> `M = (1/det) * [[dy.y, -dy.x], [-dx.y, dx.x]]`。
        let inv_det = 1.0 / det;
        let ma = dy.y * inv_det;
        let mb = -dx.y * inv_det;
        let mc = -dy.x * inv_det;
        let md = dx.x * inv_det;
        let p00 = vec2<f32>(-(ma * inv_t.x + mc * inv_t.y), -(mb * inv_t.x + md * inv_t.y));
        let ex = vec2<f32>(ma * lw, mb * lw);
        let ey = vec2<f32>(mc * lh, md * lh);
        let p10 = p00 + ex;
        let p01 = p00 + ey;
        let p11 = p10 + ey;
        let bx0 = min(min(p00.x, p10.x), min(p01.x, p11.x));
        let by0 = min(min(p00.y, p10.y), min(p01.y, p11.y));
        let bx1 = max(max(p00.x, p10.x), max(p01.x, p11.x));
        let by1 = max(max(p00.y, p10.y), max(p01.y, p11.y));

        let x0 = max(floor(bx0), floor(in.clip_rect.x)) - 1.0;
        let y0 = max(floor(by0), floor(in.clip_rect.y)) - 1.0;
        let x1 = min(ceil(bx1), ceil(in.clip_rect.z)) + 1.0;
        let y1 = min(ceil(by1), ceil(in.clip_rect.w)) + 1.0;
        if x1 <= x0 || y1 <= y0 {
            out.position = vec4<f32>(-2.0, -2.0, 0.0, 1.0);
        } else {
            let u = f32(in.vi & 1u);
            let v = f32((in.vi >> 1u) & 1u);
            let px = vec2<f32>(mix(x0, x1, u), mix(y0, y1, v));
            out.position = px_to_ndc(px);
        }
    }
    out.local_size_mode = in.local_size_mode;
    out.clip_rect = in.clip_rect;
    out.inv_origin_dx = in.inv_origin_dx;
    out.inv_dy_grad = in.inv_dy_grad;
    out.radii_x = in.radii_x;
    out.radii_y = in.radii_y;
    out.border_widths = in.border_widths;
    out.bg_color = in.bg_color;
    out.border_or_bg2 = in.border_or_bg2;
    out.shape_clip = in.shape_clip;
    return out;
}

// 读取第 `idx` 条半平面 `a*s + b*t + d >= 0`（0..3 像素盒 `[-1,1]^2`；4..7 局部盒；8..11 局部 bevel 角）。
// 零数组、零 `alloca`，彻底规避 WARP LLVM JIT 在嵌套循环动态栈索引上的编译期爆炸。
fn affine_half_plane(
    idx: u32,
    c: vec2<f32>,
    hx: vec2<f32>,
    hy: vec2<f32>,
    box_r: vec4<f32>,
    bevel_rx: vec4<f32>,
    bevel_ry: vec4<f32>,
) -> vec3<f32> {
    switch idx {
        case 0u: { return vec3<f32>(1.0, 0.0, 1.0); }
        case 1u: { return vec3<f32>(-1.0, 0.0, 1.0); }
        case 2u: { return vec3<f32>(0.0, 1.0, 1.0); }
        case 3u: { return vec3<f32>(0.0, -1.0, 1.0); }
        case 4u: { return vec3<f32>(hx.x, hy.x, c.x - box_r.x); }
        case 5u: { return vec3<f32>(-hx.x, -hy.x, box_r.z - c.x); }
        case 6u: { return vec3<f32>(hx.y, hy.y, c.y - box_r.y); }
        case 7u: { return vec3<f32>(-hx.y, -hy.y, box_r.w - c.y); }
        case 8u: {
            if bevel_rx.x > 1e-6 && bevel_ry.x > 1e-6 {
                let irx = 1.0 / bevel_rx.x;
                let iry = 1.0 / bevel_ry.x;
                return vec3<f32>(
                    hx.x * irx + hx.y * iry,
                    hy.x * irx + hy.y * iry,
                    (c.x - box_r.x) * irx + (c.y - box_r.y) * iry - 1.0,
                );
            }
            return vec3<f32>(0.0, 0.0, 1.0);
        }
        case 9u: {
            if bevel_rx.y > 1e-6 && bevel_ry.y > 1e-6 {
                let irx = 1.0 / bevel_rx.y;
                let iry = 1.0 / bevel_ry.y;
                return vec3<f32>(
                    -hx.x * irx + hx.y * iry,
                    -hy.x * irx + hy.y * iry,
                    (box_r.z - c.x) * irx + (c.y - box_r.y) * iry - 1.0,
                );
            }
            return vec3<f32>(0.0, 0.0, 1.0);
        }
        case 10u: {
            if bevel_rx.z > 1e-6 && bevel_ry.z > 1e-6 {
                let irx = 1.0 / bevel_rx.z;
                let iry = 1.0 / bevel_ry.z;
                return vec3<f32>(
                    -hx.x * irx - hx.y * iry,
                    -hy.x * irx - hy.y * iry,
                    (box_r.z - c.x) * irx + (box_r.w - c.y) * iry - 1.0,
                );
            }
            return vec3<f32>(0.0, 0.0, 1.0);
        }
        default: {
            if bevel_rx.w > 1e-6 && bevel_ry.w > 1e-6 {
                let irx = 1.0 / bevel_rx.w;
                let iry = 1.0 / bevel_ry.w;
                return vec3<f32>(
                    hx.x * irx - hx.y * iry,
                    hy.x * irx - hy.y * iry,
                    (c.x - box_r.x) * irx + (box_r.w - c.y) * iry - 1.0,
                );
            }
            return vec3<f32>(0.0, 0.0, 1.0);
        }
    }
}

// 格林公式零数组精确凸多边形半平面求交面积（`[-1, 1]^2` 与局部盒及可选 bevel 半平面求交，0.0000 LSB）。
fn affine_clip_poly_area(
    c: vec2<f32>,
    hx: vec2<f32>,
    hy: vec2<f32>,
    box_r: vec4<f32>,
    bevel_rx: vec4<f32>,
    bevel_ry: vec4<f32>,
    include_bevels: bool,
) -> f32 {
    let plane_cnt = min(select(8u, 12u, include_bevels), u_vp.params.x);
    var area2 = 0.0;
    for (var i = 0u; i < plane_cnt; i = i + 1u) {
        let raw_i = affine_half_plane(i, c, hx, hy, box_r, bevel_rx, bevel_ry);
        let len_i = length(raw_i.xy);
        if len_i <= 1e-12 {
            if raw_i.z < 0.0 {
                return 0.0;
            }
            continue;
        }
        let inv_li = 1.0 / len_i;
        let ni = raw_i.xy * inv_li;
        let di = raw_i.z * inv_li;
        if di < -1.42 {
            return 0.0;
        }
        if di > 1.42 {
            continue;
        }
        let oi = -di * ni;
        let vi = vec2<f32>(ni.y, -ni.x);
        var u_lo = -2.0;
        var u_hi = 2.0;
        for (var j = 0u; j < plane_cnt; j = j + 1u) {
            if j == i {
                continue;
            }
            let raw_j = affine_half_plane(j, c, hx, hy, box_r, bevel_rx, bevel_ry);
            let len_j = length(raw_j.xy);
            if len_j <= 1e-12 {
                if raw_j.z < 0.0 {
                    return 0.0;
                }
                continue;
            }
            let inv_lj = 1.0 / len_j;
            let nj = raw_j.xy * inv_lj;
            let dj = raw_j.z * inv_lj;
            let a_c = dot(nj, vi);
            let b_c = dot(nj, oi) + dj;
            if abs(a_c) <= 1e-6 {
                if dot(nj, ni) < 0.0 {
                    if b_c <= 1e-7 {
                        u_lo = 1.0;
                        u_hi = -1.0;
                        break;
                    }
                } else if b_c < -1e-6 || (abs(b_c) <= 1e-6 && (dj < di || (dj == di && j < i))) {
                    u_lo = 1.0;
                    u_hi = -1.0;
                    break;
                }
            } else {
                let u_cut = -b_c / a_c;
                if a_c > 0.0 {
                    u_lo = max(u_lo, u_cut);
                } else {
                    u_hi = min(u_hi, u_cut);
                }
                if u_lo >= u_hi {
                    break;
                }
            }
        }
        if u_hi > u_lo {
            area2 = area2 + di * (u_hi - u_lo);
        }
    }
    return clamp(area2 * 0.125, 0.0, 1.0);
}

fn affine_corner_eval_f(u0: f32, du: f32, v0: f32, dv: f32, rx: f32, ry: f32, p: f32, s: f32) -> f32 {
    let un = max((u0 + s * du) / rx, 0.0);
    let vn = max((v0 + s * dv) / ry, 0.0);
    if abs(p - 2.0) < 1e-4 {
        return un * un + vn * vn - 1.0;
    }
    if abs(p - 1.0) < 1e-4 {
        return un + vn - 1.0;
    }
    if abs(p - 4.0) < 1e-4 {
        let u2 = un * un;
        let v2 = vn * vn;
        return u2 * u2 + v2 * v2 - 1.0;
    }
    let up = select(pow(max(un, 1e-30), p), 0.0, un <= 1e-20);
    let vp = select(pow(max(vn, 1e-30), p), 0.0, vn <= 1e-20);
    return up + vp - 1.0;
}

// 用单个凸超椭圆角精确裁剪 1D 扫描线段 `[s_lo, s_hi]`（解析极小值 + 单层锁定二分，零深层嵌套循环）。
fn affine_clip_1d_corner(
    iv: vec2<f32>,
    p0: vec2<f32>,
    d: vec2<f32>,
    corner_c: vec2<f32>,
    sgn: vec2<f32>,
    rx: f32,
    ry: f32,
    p: f32,
) -> vec2<f32> {
    let s_lo = iv.x;
    let s_hi = iv.y;
    if rx <= 1e-6 || ry <= 1e-6 || p <= 0.0 || s_lo >= s_hi {
        return iv;
    }
    let u0 = sgn.x * (p0.x - corner_c.x);
    let du = sgn.x * d.x;
    let v0 = sgn.y * (p0.y - corner_c.y);
    let dv = sgn.y * d.y;

    var qa = s_lo;
    var qb = s_hi;
    var valid_q = true;
    if abs(du) < 1e-10 {
        if u0 <= 0.0 {
            valid_q = false;
        }
    } else {
        let z = -u0 / du;
        if du > 0.0 {
            qa = max(qa, z);
        } else {
            qb = min(qb, z);
        }
    }
    if valid_q {
        if abs(dv) < 1e-10 {
            if v0 <= 0.0 {
                valid_q = false;
            }
        } else {
            let z = -v0 / dv;
            if dv > 0.0 {
                qa = max(qa, z);
            } else {
                qb = min(qb, z);
            }
        }
    }
    if !valid_q || qa >= qb {
        return iv;
    }

    let fa = affine_corner_eval_f(u0, du, v0, dv, rx, ry, p, qa);
    let fb = affine_corner_eval_f(u0, du, v0, dv, rx, ry, p, qb);
    if fa <= 0.0 && fb <= 0.0 {
        return iv;
    }

    var ia = 1.0;
    var ib = -1.0;
    if abs(p - 1.0) < 1e-4 {
        let c0 = u0 / rx + v0 / ry - 1.0;
        let c1 = du / rx + dv / ry;
        if abs(c1) < 1e-10 {
            if c0 <= 0.0 {
                ia = qa;
                ib = qb;
            }
        } else {
            let z = -c0 / c1;
            if c1 > 0.0 {
                ia = qa;
                ib = min(qb, z);
            } else {
                ia = max(qa, z);
                ib = qb;
            }
        }
    } else if abs(p - 2.0) < 1e-4 {
        let un0 = u0 / rx;
        let dun = du / rx;
        let vn0 = v0 / ry;
        let dvn = dv / ry;
        let a_q = dun * dun + dvn * dvn;
        let b_q = un0 * dun + vn0 * dvn;
        let c_q = un0 * un0 + vn0 * vn0 - 1.0;
        let disc = b_q * b_q - a_q * c_q;
        if disc > 0.0 && a_q > 1e-12 {
            let sq = sqrt(disc);
            ia = max(qa, (-b_q - sq) / a_q);
            ib = min(qb, (-b_q + sq) / a_q);
        }
    } else {
        // 严格凸函数 `f(s) = un(s)^p + vn(s)^p - 1` 的唯一极小值满足 `f'(s*) = 0`，
        // 闭式求解 `un/vn = (|b|/|a|)^(1/(p-1))`（防溢出取较小数做底），彻底消除黄金分割嵌套循环。
        var need_left = false;
        var need_right = false;
        var split_s = qb;
        if fa > 0.0 && fb > 0.0 {
            let a_s = du / rx;
            let b_s = dv / ry;
            if a_s * b_s < 0.0 {
                let un0 = u0 / rx;
                let vn0 = v0 / ry;
                let inv_pm1 = 1.0 / max(p - 1.0, 1e-4);
                var s_star = 0.5 * (qa + qb);
                if abs(a_s) >= abs(b_s) {
                    let ratio = pow(max(abs(b_s) / abs(a_s), 1e-30), inv_pm1);
                    s_star = (ratio * vn0 - un0) / (a_s - ratio * b_s);
                } else {
                    let ratio = pow(max(abs(a_s) / abs(b_s), 1e-30), inv_pm1);
                    s_star = (ratio * un0 - vn0) / (b_s - ratio * a_s);
                }
                split_s = clamp(s_star, qa, qb);
                if affine_corner_eval_f(u0, du, v0, dv, rx, ry, p, split_s) < 0.0 {
                    need_left = true;
                    need_right = true;
                }
            }
        } else if fa > 0.0 {
            need_left = true;
            split_s = qb;
            ib = qb;
        } else {
            need_right = true;
            split_s = qa;
            ia = qa;
        }
        if need_left || need_right {
            var la0 = qa;
            var lb0 = split_s;
            var la1 = split_s;
            var lb1 = qb;
            let loop14 = min(14u, u_vp.params.x);
            for (var it = 0u; it < loop14; it = it + 1u) {
                if need_left {
                    let m0 = 0.5 * (la0 + lb0);
                    if affine_corner_eval_f(u0, du, v0, dv, rx, ry, p, m0) > 0.0 {
                        la0 = m0;
                    } else {
                        lb0 = m0;
                    }
                }
                if need_right {
                    let m1 = 0.5 * (la1 + lb1);
                    if affine_corner_eval_f(u0, du, v0, dv, rx, ry, p, m1) > 0.0 {
                        lb1 = m1;
                    } else {
                        la1 = m1;
                    }
                }
            }
            if need_left {
                ia = 0.5 * (la0 + lb0);
            }
            if need_right {
                ib = 0.5 * (la1 + lb1);
            }
        }
    }

    if ia >= ib {
        if qa <= s_lo + 1e-6 && qb >= s_hi - 1e-6 {
            return vec2<f32>(1.0, -1.0);
        }
        if qa <= s_lo + 1e-6 {
            return vec2<f32>(qb, s_hi);
        }
        return vec2<f32>(s_lo, qa);
    }
    var nlo = s_lo;
    var nhi = s_hi;
    if ia > qa + 1e-7 {
        nlo = max(nlo, ia);
    }
    if ib < qb - 1e-7 {
        nhi = min(nhi, ib);
    }
    return vec2<f32>(nlo, nhi);
}

fn affine_box_1d_interval(p0: vec2<f32>, d: vec2<f32>, box_r: vec4<f32>) -> vec2<f32> {
    var s_lo = -1.0;
    var s_hi = 1.0;
    if abs(d.x) < 1e-10 {
        if p0.x < box_r.x || p0.x > box_r.z {
            return vec2<f32>(1.0, -1.0);
        }
    } else {
        let t1 = (box_r.x - p0.x) / d.x;
        let t2 = (box_r.z - p0.x) / d.x;
        s_lo = max(s_lo, min(t1, t2));
        s_hi = min(s_hi, max(t1, t2));
        if s_lo >= s_hi {
            return vec2<f32>(1.0, -1.0);
        }
    }
    if abs(d.y) < 1e-10 {
        if p0.y < box_r.y || p0.y > box_r.w {
            return vec2<f32>(1.0, -1.0);
        }
    } else {
        let t1 = (box_r.y - p0.y) / d.y;
        let t2 = (box_r.w - p0.y) / d.y;
        s_lo = max(s_lo, min(t1, t2));
        s_hi = min(s_hi, max(t1, t2));
    }
    return vec2<f32>(s_lo, s_hi);
}

// 仿射像素平行四边形 `c + s*hx + t*hy (s,t ∈ [-1, 1])` 与局部凸椭圆/超椭圆圆角盒的精确覆盖率。
fn affine_shape_coverage(
    c: vec2<f32>,
    hx_in: vec2<f32>,
    hy_in: vec2<f32>,
    box_r: vec4<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    cp: vec4<f32>,
) -> f32 {
    if box_r.z <= box_r.x || box_r.w <= box_r.y {
        return 0.0;
    }
    let ex = abs(hx_in.x) + abs(hy_in.x);
    let ey = abs(hx_in.y) + abs(hy_in.y);
    if c.x + ex <= box_r.x || c.x - ex >= box_r.z || c.y + ey <= box_r.y || c.y - ey >= box_r.w {
        return 0.0;
    }

    let t_tl = rx.x > 1e-6 && ry.x > 1e-6 && cp.x > 0.0 && (c.x - ex < box_r.x + rx.x) && (c.y - ey < box_r.y + ry.x);
    let t_tr = rx.y > 1e-6 && ry.y > 1e-6 && cp.y > 0.0 && (c.x + ex > box_r.z - rx.y) && (c.y - ey < box_r.y + ry.y);
    let t_br = rx.z > 1e-6 && ry.z > 1e-6 && cp.z > 0.0 && (c.x + ex > box_r.z - rx.z) && (c.y + ey > box_r.w - ry.z);
    let t_bl = rx.w > 1e-6 && ry.w > 1e-6 && cp.w > 0.0 && (c.x - ex < box_r.x + rx.w) && (c.y + ey > box_r.w - ry.w);
    let any_touch = t_tl || t_tr || t_br || t_bl;
    if !any_touch
        && c.x - ex >= box_r.x
        && c.x + ex <= box_r.z
        && c.y - ey >= box_r.y
        && c.y + ey <= box_r.w
    {
        return 1.0;
    }

    // 未触及任何圆角或全部触及角均为 `bevel (p == 1)` 时共用单份精确多边形半平面裁剪（0.0000 LSB），
    // 消除 `affine_clip_poly_area` 栈数组多份内联以压缩 DXIL 体积与 WARP JIT 编译时间。
    let all_bevel = !any_touch
        || ((!t_tl || abs(cp.x - 1.0) < 1e-4)
            && (!t_tr || abs(cp.y - 1.0) < 1e-4)
            && (!t_br || abs(cp.z - 1.0) < 1e-4)
            && (!t_bl || abs(cp.w - 1.0) < 1e-4));
    if all_bevel {
        let brx = vec4<f32>(
            select(0.0, rx.x, t_tl),
            select(0.0, rx.y, t_tr),
            select(0.0, rx.z, t_br),
            select(0.0, rx.w, t_bl),
        );
        let bry = vec4<f32>(
            select(0.0, ry.x, t_tl),
            select(0.0, ry.y, t_tr),
            select(0.0, ry.z, t_br),
            select(0.0, ry.w, t_bl),
        );
        return affine_clip_poly_area(c, hx_in, hy_in, box_r, brx, bry, any_touch);
    }

    // 遍历全部实际触及且曲边切过像素平行四边形的活跃角，按最陡超椭圆法向选扫描轴 `s`（兼容 `r > W/2` 单大角）。
    var best_ratio = 2.0;
    var best_swap = false;
    let loop4 = min(4u, u_vp.params.x);
    for (var ci = 0u; ci < loop4; ci = ci + 1u) {
        let crx = select(select(rx.z, rx.w, ci == 3u), select(rx.x, rx.y, ci == 1u), ci < 2u);
        let cry = select(select(ry.z, ry.w, ci == 3u), select(ry.x, ry.y, ci == 1u), ci < 2u);
        let ccp = select(select(cp.z, cp.w, ci == 3u), select(cp.x, cp.y, ci == 1u), ci < 2u);
        if crx <= 1e-6 || cry <= 1e-6 || ccp <= 0.0 {
            continue;
        }
        let is_right = (ci == 1u) || (ci == 2u);
        let is_bot = (ci == 2u) || (ci == 3u);
        let hit_x = select((c.x - ex < box_r.x + crx), (c.x + ex > box_r.z - crx), is_right);
        let hit_y = select((c.y - ey < box_r.y + cry), (c.y + ey > box_r.w - cry), is_bot);
        if !(hit_x && hit_y) {
            continue;
        }
        let dx_min = max(select((c.x - ex) - box_r.x, box_r.z - (c.x + ex), is_right), 0.0);
        let dy_min = max(select((c.y - ey) - box_r.y, box_r.w - (c.y + ey), is_bot), 0.0);
        let u_max = clamp(1.0 - dx_min / crx, 0.0, 1.0);
        let v_max = clamp(1.0 - dy_min / cry, 0.0, 1.0);
        if se_eval_unit(u_max, v_max, ccp) < 1.0 - 1e-5 {
            continue;
        }
        let dx = clamp(select(c.x - box_r.x, box_r.z - c.x, is_right), 0.0, crx);
        let dy = clamp(select(c.y - box_r.y, box_r.w - c.y, is_bot), 0.0, cry);
        let u = clamp(1.0 - dx / crx, 1e-4, 1.0);
        let v = clamp(1.0 - dy / cry, 1e-4, 1.0);
        let nx = select(-1.0, 1.0, is_right) * se_grad_pow(u, ccp) / crx;
        let ny = select(-1.0, 1.0, is_bot) * se_grad_pow(v, ccp) / cry;
        let dhx = abs(hx_in.x * nx + hx_in.y * ny);
        let dhy = abs(hy_in.x * nx + hy_in.y * ny);
        let ratio = min(dhx, dhy) / max(max(dhx, dhy), 1e-12);
        if ratio < best_ratio {
            best_ratio = ratio;
            best_swap = dhx < dhy;
        }
    }
    var hx = hx_in;
    var hy = hy_in;
    if best_swap {
        hx = hy_in;
        hy = hx_in;
    }

    // 紧缩 `t ∈ [t_lo, t_hi]` 至平行四边形与局部盒相交区间。
    var t_lo = -1.0;
    var t_hi = 1.0;
    let ahx_x = abs(hx.x);
    if abs(hy.x) < 1e-10 {
        if c.x < box_r.x - ahx_x || c.x > box_r.z + ahx_x {
            return 0.0;
        }
    } else {
        let t1 = (box_r.x - ahx_x - c.x) / hy.x;
        let t2 = (box_r.z + ahx_x - c.x) / hy.x;
        t_lo = max(t_lo, min(t1, t2));
        t_hi = min(t_hi, max(t1, t2));
    }
    let ahx_y = abs(hx.y);
    if abs(hy.y) < 1e-10 {
        if c.y < box_r.y - ahx_y || c.y > box_r.w + ahx_y {
            return 0.0;
        }
    } else {
        let t1 = (box_r.y - ahx_y - c.y) / hy.y;
        let t2 = (box_r.w + ahx_y - c.y) / hy.y;
        t_lo = max(t_lo, min(t1, t2));
        t_hi = min(t_hi, max(t1, t2));
    }
    if t_hi <= t_lo {
        return 0.0;
    }

    // 4-panel 复合 GL4 × 4 角扁平单循环（64 步 = 16 切片 × 4 角，最大循环嵌套深度 <= 3）。
    let dt = (t_hi - t_lo) * 0.25;
    let half = 0.5 * dt;
    let loop64 = min(64u, u_vp.params.x * 4u);
    var total = 0.0;
    var p0 = c;
    var wk = 0.0;
    var iv = vec2<f32>(1.0, -1.0);
    for (var step = 0u; step < loop64; step = step + 1u) {
        let ci = step & 3u;
        if ci == 0u {
            let k = step >> 2u;
            let panel = k >> 2u;
            let gi = k & 3u;
            let mid = t_lo + (f32(panel) + 0.5) * dt;
            let xk = select(SE_GL4_X0, SE_GL4_X1, gi >= 2u);
            wk = select(SE_GL4_W0, SE_GL4_W1, gi >= 2u);
            let sgn = select(-1.0, 1.0, (gi & 1u) != 0u);
            p0 = c + (mid + sgn * half * xk) * hy;
            iv = affine_box_1d_interval(p0, hx, box_r);
        }
        if iv.x < iv.y {
            let crx = select(select(rx.z, rx.w, ci == 3u), select(rx.x, rx.y, ci == 1u), ci < 2u);
            let cry = select(select(ry.z, ry.w, ci == 3u), select(ry.x, ry.y, ci == 1u), ci < 2u);
            let ccp = select(select(cp.z, cp.w, ci == 3u), select(cp.x, cp.y, ci == 1u), ci < 2u);
            if crx > 1e-6 && cry > 1e-6 && ccp > 0.0 {
                let is_right = (ci == 1u) || (ci == 2u);
                let is_bot = (ci == 2u) || (ci == 3u);
                let cc = vec2<f32>(
                    select(box_r.x + crx, box_r.z - crx, is_right),
                    select(box_r.y + cry, box_r.w - cry, is_bot),
                );
                let csgn = vec2<f32>(select(-1.0, 1.0, is_right), select(-1.0, 1.0, is_bot));
                iv = affine_clip_1d_corner(iv, p0, hx, cc, csgn, crx, cry, ccp);
            }
        }
        if ci == 3u {
            total = total + half * wk * max(iv.y - iv.x, 0.0);
        }
    }
    return clamp(0.25 * total, 0.0, 1.0);
}

@fragment
fn fs_quad_affine(in: AffineQuadVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let clip_m = active_clip_mask_coverage(pos);
    if clip_m <= 0.0 {
        discard;
    }

    // 先在屏幕空间将像素盒 `[pos - 0.5, pos + 0.5]` 与 `in.clip_rect` 精确求交，再把裁剪子盒映射至局部平行四边形，
    // 彻底消除分数 DPI 下轴对齐 `clip_rect` 边与仿射卡边的双倍变暗（未剪枝圆角 `ClipChain` 已在 CPU 侧回退 Tier-1）。
    let px0 = max(pos.x - 0.5, in.clip_rect.x);
    let px1 = min(pos.x + 0.5, in.clip_rect.z);
    let py0 = max(pos.y - 0.5, in.clip_rect.y);
    let py1 = min(pos.y + 0.5, in.clip_rect.w);
    if px1 <= px0 || py1 <= py0 {
        discard;
    }
    let sub_area = (px1 - px0) * (py1 - py0);
    let cx_s = 0.5 * (px0 + px1);
    let cy_s = 0.5 * (py0 + py1);
    let hw_s = 0.5 * (px1 - px0);
    let hh_s = 0.5 * (py1 - py0);

    let inv_t = in.inv_origin_dx.xy;
    let dx = in.inv_origin_dx.zw;
    let dy = in.inv_dy_grad.xy;
    let c = inv_t + cx_s * dx + cy_s * dy;
    let hx = hw_s * dx;
    let hy = hh_s * dy;
    let outer_rect = vec4<f32>(0.0, 0.0, in.local_size_mode.x, in.local_size_mode.y);
    let corner_p = unpack_corner_p(in.shape_clip.zw);
    let mode = in.local_size_mode.z;
    let is_grad = mode > 1.5 && mode < 2.5;
    let bw = in.border_widths;
    let has_border = !is_grad && (bw.x + bw.y + bw.z + bw.w) > 0.0 && in.border_or_bg2.a > 0.0;

    var inner_rect = outer_rect;
    var inner_rx = vec4<f32>(0.0);
    var inner_ry = vec4<f32>(0.0);
    if has_border {
        inner_rect = vec4<f32>(
            bw.w,
            bw.x,
            in.local_size_mode.x - bw.y,
            in.local_size_mode.y - bw.z,
        );
        let iw = max(inner_rect.z - inner_rect.x, 0.0);
        let ih = max(inner_rect.w - inner_rect.y, 0.0);
        let fac = vec4<f32>(
            corner_inset_radius_factor(corner_p.x),
            corner_inset_radius_factor(corner_p.y),
            corner_inset_radius_factor(corner_p.z),
            corner_inset_radius_factor(corner_p.w),
        );
        inner_rx = max(in.radii_x - vec4<f32>(bw.w, bw.y, bw.y, bw.w) * fac, vec4<f32>(0.0));
        inner_ry = max(in.radii_y - vec4<f32>(bw.x, bw.x, bw.z, bw.z) * fac, vec4<f32>(0.0));
        let keep = (inner_rx > vec4<f32>(1e-6)) & (inner_ry > vec4<f32>(1e-6));
        inner_rx = select(vec4<f32>(0.0), inner_rx, keep);
        inner_ry = select(vec4<f32>(0.0), inner_ry, keep);
        let sum_top = inner_rx.x + inner_rx.y;
        let sum_bot = inner_rx.w + inner_rx.z;
        let sum_lft = inner_ry.x + inner_ry.w;
        let sum_rgt = inner_ry.y + inner_ry.z;
        let f = clamp(
            min(
                min(select(1.0, iw / sum_top, sum_top > 0.0), select(1.0, iw / sum_bot, sum_bot > 0.0)),
                min(select(1.0, ih / sum_lft, sum_lft > 0.0), select(1.0, ih / sum_rgt, sum_rgt > 0.0)),
            ),
            0.0,
            1.0,
        );
        inner_rx = inner_rx * f;
        inner_ry = inner_ry * f;
    }

    // 用 uniform 上界单循环共享唯一一份 `affine_shape_coverage`（避免 DXC 双倍内联 4 层嵌套循环触发 WARP JIT 退化）。
    var raw_cov_outer = 0.0;
    var raw_cov_inner = 0.0;
    let pass_count = min(select(1u, 2u, has_border), u_vp.params.x);
    for (var pass_idx = 0u; pass_idx < pass_count; pass_idx = pass_idx + 1u) {
        let is_inner = pass_idx == 1u;
        let q_rect = select(outer_rect, inner_rect, is_inner);
        let q_rx = select(in.radii_x, inner_rx, is_inner);
        let q_ry = select(in.radii_y, inner_ry, is_inner);
        let q_cov = affine_shape_coverage(c, hx, hy, q_rect, q_rx, q_ry, corner_p);
        if is_inner {
            raw_cov_inner = q_cov;
        } else {
            raw_cov_outer = q_cov;
            if raw_cov_outer <= 0.0 {
                break;
            }
        }
    }

    let cov_outer = sub_area * raw_cov_outer;
    if cov_outer <= 0.0 {
        discard;
    }

    if is_grad {
        let t = clamp(dot(pos, in.inv_dy_grad.zw) - in.local_size_mode.w, 0.0, 1.0);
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

    let bg_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);
    if !has_border {
        return bg_pm * (cov_outer * clip_m);
    }

    let cov_inner = sub_area * min(raw_cov_inner, raw_cov_outer);
    let cov_ring = clamp(cov_outer - cov_inner, 0.0, 1.0);
    let bd_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
    if mode > 0.5 && mode < 1.5 {
        return (bd_pm * cov_ring + bg_pm * cov_inner) * clip_m;
    }
    return (bd_pm * cov_ring + bg_pm * (cov_outer - bd_pm.a * cov_ring)) * clip_m;
}

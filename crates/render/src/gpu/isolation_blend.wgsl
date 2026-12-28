// ZenUI 隔离图层合成与全部 16 种 W3C `<blend-mode>` / Porter-Duff / FP16 感知加色混合着色器。
//
// 严格契约：
// - 输入 `t_child` 与 `t_backdrop` 均为预乘 RGBA（支持 8-bit UNORM 与 `Rgba16Float` 扩展线性）；
// - 全部读取走 `textureLoad`（零采样器占用，杜绝跨槽双线性渗色，且严禁采样当前绑定的颜色附件）；
// - `COMPOSE_PLUS` 保持 RGB 不夹紧相加、Alpha 强制夹紧 `min(a_s + a_d, 1.0)`；
// - `COMPOSE_PLUS_LIGHTER` 对 RGB 与 Alpha 双向强制夹紧 `min(vec4(1.0), s + d)`；
// - 裁剪掩码遵循 `mix(backdrop, composed, clip_cov)`，确保裁剪外区域在 `SrcIn`/`Copy` 等破坏性算子下原样保留。

struct IsoBlendUniform {
    // 父目标物理像素绘制框 [x0, y0, x1, y1]
    dst_rect: vec4<f32>,
    // [2.0 / dst_w, 2.0 / dst_h, dst_w, dst_h]
    dst_scale_size: vec4<f32>,
    // [child_origin_x, child_origin_y, child_w, child_h]（子图层在父目标坐标系中的起点与有效宽高）
    child_origin_size: vec4<f32>,
    // [backdrop_off_x, backdrop_off_y, clip_off_x, clip_off_y]
    backdrop_clip_offset: vec4<f32>,
    // 裁剪掩码在父目标坐标系中的有效矩形 [cx0, cy0, cx1, cy1]
    clip_rect: vec4<f32>,
    // [compose_mode, mix_mode, bitcast<u32>(opacity), flags (bit 0 = has_clip_mask, bit 1 = child_offset_1px_gutter, bit 2 = has_backdrop)]
    params: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_iso: IsoBlendUniform;

@group(1) @binding(0)
var t_child: texture_2d<f32>;

@group(1) @binding(1)
var t_backdrop: texture_2d<f32>;

@group(1) @binding(2)
var t_iso_clip_mask: texture_2d<f32>;

const COMPOSE_CLEAR: u32 = 0u;
const COMPOSE_COPY: u32 = 1u;
const COMPOSE_DEST: u32 = 2u;
const COMPOSE_SRC_OVER: u32 = 3u;
const COMPOSE_DEST_OVER: u32 = 4u;
const COMPOSE_SRC_IN: u32 = 5u;
const COMPOSE_DEST_IN: u32 = 6u;
const COMPOSE_SRC_OUT: u32 = 7u;
const COMPOSE_DEST_OUT: u32 = 8u;
const COMPOSE_SRC_ATOP: u32 = 9u;
const COMPOSE_DEST_ATOP: u32 = 10u;
const COMPOSE_XOR: u32 = 11u;
const COMPOSE_PLUS: u32 = 12u;
const COMPOSE_PLUS_LIGHTER: u32 = 13u;

const MIX_NORMAL: u32 = 0u;
const MIX_MULTIPLY: u32 = 1u;
const MIX_SCREEN: u32 = 2u;
const MIX_OVERLAY: u32 = 3u;
const MIX_DARKEN: u32 = 4u;
const MIX_LIGHTEN: u32 = 5u;
const MIX_COLOR_DODGE: u32 = 6u;
const MIX_COLOR_BURN: u32 = 7u;
const MIX_HARD_LIGHT: u32 = 8u;
const MIX_SOFT_LIGHT: u32 = 9u;
const MIX_DIFFERENCE: u32 = 10u;
const MIX_EXCLUSION: u32 = 11u;
const MIX_HUE: u32 = 12u;
const MIX_SATURATION: u32 = 13u;
const MIX_COLOR: u32 = 14u;
const MIX_LUMINOSITY: u32 = 15u;

@vertex
fn vs_iso_blend(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let u = f32(vi & 1u);
    let v = f32((vi >> 1u) & 1u);
    let px = vec2<f32>(
        mix(u_iso.dst_rect.x, u_iso.dst_rect.z, u),
        mix(u_iso.dst_rect.y, u_iso.dst_rect.w, v),
    );
    return vec4<f32>(
        px.x * u_iso.dst_scale_size.x - 1.0,
        1.0 - px.y * u_iso.dst_scale_size.y,
        0.0,
        1.0,
    );
}

fn iso_screen(cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    return cb + cs - (cb * cs);
}

fn iso_color_dodge(cb: f32, cs: f32) -> f32 {
    if cb == 0.0 {
        return 0.0;
    } else if cs >= 1.0 {
        return 1.0;
    } else {
        return min(1.0, cb / (1.0 - cs));
    }
}

fn iso_color_burn(cb: f32, cs: f32) -> f32 {
    if cb >= 1.0 {
        return 1.0;
    } else if cs <= 0.0 {
        return 0.0;
    } else {
        return 1.0 - min(1.0, (1.0 - cb) / cs);
    }
}

fn iso_hard_light(cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    return select(iso_screen(cb, 2.0 * cs - 1.0), cb * 2.0 * cs, cs <= vec3<f32>(0.5));
}

fn iso_soft_light(cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    let d = select(
        sqrt(max(cb, vec3<f32>(0.0))),
        ((16.0 * cb - 12.0) * cb + 4.0) * cb,
        cb <= vec3<f32>(0.25),
    );
    return select(
        cb + (2.0 * cs - 1.0) * (d - cb),
        cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb),
        cs <= vec3<f32>(0.5),
    );
}

fn iso_sat(c: vec3<f32>) -> f32 {
    return max(c.x, max(c.y, c.z)) - min(c.x, min(c.y, c.z));
}

fn iso_lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.3, 0.59, 0.11));
}

fn iso_clip_color(c_in: vec3<f32>) -> vec3<f32> {
    var c = c_in;
    let l = iso_lum(c);
    let n = min(c.x, min(c.y, c.z));
    let x = max(c.x, max(c.y, c.z));
    if n < 0.0 && (l - n) > 0.0 {
        c = l + (((c - l) * l) / (l - n));
    }
    if x > 1.0 && (x - l) > 0.0 {
        c = l + (((c - l) * (1.0 - l)) / (x - l));
    }
    return c;
}

fn iso_set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    return iso_clip_color(c + (l - iso_lum(c)));
}

fn iso_set_sat_inner(
    cmin: ptr<function, f32>,
    cmid: ptr<function, f32>,
    cmax: ptr<function, f32>,
    s: f32,
) {
    if *cmax > *cmin {
        *cmid = ((*cmid - *cmin) * s) / (*cmax - *cmin);
        *cmax = s;
    } else {
        *cmid = 0.0;
        *cmax = 0.0;
    }
    *cmin = 0.0;
}

fn iso_set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    var r = c.r;
    var g = c.g;
    var b = c.b;
    if r <= g {
        if g <= b {
            iso_set_sat_inner(&r, &g, &b, s);
        } else if r <= b {
            iso_set_sat_inner(&r, &b, &g, s);
        } else {
            iso_set_sat_inner(&b, &r, &g, s);
        }
    } else if r <= b {
        iso_set_sat_inner(&g, &r, &b, s);
    } else if g <= b {
        iso_set_sat_inner(&g, &b, &r, s);
    } else {
        iso_set_sat_inner(&b, &g, &r, s);
    }
    return vec3<f32>(r, g, b);
}

fn iso_blend_mix(cb: vec3<f32>, cs: vec3<f32>, mode: u32) -> vec3<f32> {
    switch mode {
        case MIX_MULTIPLY { return cb * cs; }
        case MIX_SCREEN { return iso_screen(cb, cs); }
        case MIX_OVERLAY { return iso_hard_light(cs, cb); }
        case MIX_DARKEN { return min(cb, cs); }
        case MIX_LIGHTEN { return max(cb, cs); }
        case MIX_COLOR_DODGE {
            return vec3<f32>(
                iso_color_dodge(cb.x, cs.x),
                iso_color_dodge(cb.y, cs.y),
                iso_color_dodge(cb.z, cs.z),
            );
        }
        case MIX_COLOR_BURN {
            return vec3<f32>(
                iso_color_burn(cb.x, cs.x),
                iso_color_burn(cb.y, cs.y),
                iso_color_burn(cb.z, cs.z),
            );
        }
        case MIX_HARD_LIGHT { return iso_hard_light(cb, cs); }
        case MIX_SOFT_LIGHT { return iso_soft_light(cb, cs); }
        case MIX_DIFFERENCE { return abs(cb - cs); }
        case MIX_EXCLUSION { return cb + cs - 2.0 * cb * cs; }
        case MIX_HUE { return iso_set_lum(iso_set_sat(cs, iso_sat(cb)), iso_lum(cb)); }
        case MIX_SATURATION { return iso_set_lum(iso_set_sat(cb, iso_sat(cs)), iso_lum(cb)); }
        case MIX_COLOR { return iso_set_lum(cs, iso_lum(cb)); }
        case MIX_LUMINOSITY { return iso_set_lum(cb, iso_lum(cs)); }
        default { return cs; }
    }
}

fn iso_compose_unpremul(cb: vec3<f32>, cs: vec3<f32>, ab: f32, as_: f32, mode: u32) -> vec4<f32> {
    if mode == COMPOSE_PLUS_LIGHTER {
        return min(vec4<f32>(1.0), vec4<f32>(as_ * cs + ab * cb, as_ + ab));
    }
    var fa = 0.0;
    var fb = 0.0;
    switch mode {
        case COMPOSE_COPY {
            fa = 1.0;
            fb = 0.0;
        }
        case COMPOSE_DEST {
            fa = 0.0;
            fb = 1.0;
        }
        case COMPOSE_SRC_OVER {
            fa = 1.0;
            fb = 1.0 - as_;
        }
        case COMPOSE_DEST_OVER {
            fa = 1.0 - ab;
            fb = 1.0;
        }
        case COMPOSE_SRC_IN {
            fa = ab;
            fb = 0.0;
        }
        case COMPOSE_DEST_IN {
            fa = 0.0;
            fb = as_;
        }
        case COMPOSE_SRC_OUT {
            fa = 1.0 - ab;
            fb = 0.0;
        }
        case COMPOSE_DEST_OUT {
            fa = 0.0;
            fb = 1.0 - as_;
        }
        case COMPOSE_SRC_ATOP {
            fa = ab;
            fb = 1.0 - as_;
        }
        case COMPOSE_DEST_ATOP {
            fa = 1.0 - ab;
            fb = as_;
        }
        case COMPOSE_XOR {
            fa = 1.0 - ab;
            fb = 1.0 - as_;
        }
        case COMPOSE_PLUS {
            fa = 1.0;
            fb = 1.0;
        }
        default {}
    }
    let as_fa = as_ * fa;
    let ab_fb = ab * fb;
    let co = as_fa * cs + ab_fb * cb;
    return vec4<f32>(co, min(as_fa + ab_fb, 1.0));
}

fn iso_blend_mix_compose(
    backdrop: vec4<f32>,
    src: vec4<f32>,
    compose_mode: u32,
    mix_mode: u32,
) -> vec4<f32> {
    // 常规 Mix::Normal 下直接使用预乘公式：既无零 Alpha 除法，也完整保留 FP16 > 1.0 扩展色域数值。
    if mix_mode == MIX_NORMAL {
        switch compose_mode {
            case COMPOSE_SRC_OVER { return src + backdrop * (1.0 - src.a); }
            case COMPOSE_SRC_IN { return src * backdrop.a; }
            case COMPOSE_PLUS { return vec4<f32>(src.rgb + backdrop.rgb, min(src.a + backdrop.a, 1.0)); }
            case COMPOSE_PLUS_LIGHTER { return min(vec4<f32>(1.0), src + backdrop); }
            case COMPOSE_COPY { return src; }
            case COMPOSE_CLEAR { return vec4<f32>(0.0); }
            case COMPOSE_DEST { return backdrop; }
            case COMPOSE_DEST_OVER { return backdrop + src * (1.0 - backdrop.a); }
            case COMPOSE_DEST_IN { return backdrop * src.a; }
            case COMPOSE_SRC_OUT { return src * (1.0 - backdrop.a); }
            case COMPOSE_DEST_OUT { return backdrop * (1.0 - src.a); }
            case COMPOSE_SRC_ATOP { return src * backdrop.a + backdrop * (1.0 - src.a); }
            case COMPOSE_DEST_ATOP { return backdrop * src.a + src * (1.0 - backdrop.a); }
            case COMPOSE_XOR { return src * (1.0 - backdrop.a) + backdrop * (1.0 - src.a); }
            default { return vec4<f32>(0.0); }
        }
    }

    if mix_mode != MIX_NORMAL && compose_mode == COMPOSE_SRC_OVER && src.a <= 0.0 {
        return backdrop;
    }
    var cs = select(vec3<f32>(0.0), src.rgb / src.a, src.a > 1e-7);
    let cb = select(vec3<f32>(0.0), backdrop.rgb / backdrop.a, backdrop.a > 1e-7);
    let mixed = iso_blend_mix(cb, cs, mix_mode);
    cs = mix(cs, mixed, backdrop.a);

    if compose_mode == COMPOSE_SRC_OVER {
        let co = mix(backdrop.rgb, cs, src.a);
        return vec4<f32>(co, src.a + backdrop.a * (1.0 - src.a));
    }
    return iso_compose_unpremul(cb, cs, backdrop.a, src.a, compose_mode);
}

fn iso_load_child(parent_xy: vec2<f32>) -> vec4<f32> {
    let opacity = bitcast<f32>(u_iso.params.z);
    let local = parent_xy - u_iso.child_origin_size.xy;
    if local.x < 0.0
        || local.y < 0.0
        || local.x >= u_iso.child_origin_size.z
        || local.y >= u_iso.child_origin_size.w
    {
        return vec4<f32>(0.0);
    }
    let gutter = select(0, 1, (u_iso.params.w & 2u) != 0u);
    let tex_xy = vec2<i32>(floor(local)) + vec2<i32>(gutter, gutter);
    return textureLoad(t_child, tex_xy, 0) * opacity;
}

fn iso_load_clip_cov(parent_xy: vec2<f32>) -> f32 {
    if (u_iso.params.w & 1u) == 0u {
        return 1.0;
    }
    let r = u_iso.clip_rect;
    if parent_xy.x < r.x || parent_xy.y < r.y || parent_xy.x >= r.z || parent_xy.y >= r.w {
        return 0.0;
    }
    let tex_xy = vec2<i32>(floor(parent_xy + u_iso.backdrop_clip_offset.zw));
    return clamp(textureLoad(t_iso_clip_mask, tex_xy, 0).r, 0.0, 1.0);
}

// 乒乓快照着色器混合入口（BlendMode::Replace）：覆盖全部 16 种 W3C 混合模式、SrcIn 与 FP16 Plus/PlusLighter。
@fragment
fn fs_iso_blend_snapshot(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let parent_xy = frag_pos.xy;
    var backdrop = vec4<f32>(0.0);
    if (u_iso.params.w & 4u) != 0u {
        let bd_xy = vec2<i32>(floor(parent_xy + u_iso.backdrop_clip_offset.xy));
        backdrop = textureLoad(t_backdrop, bd_xy, 0);
    }
    let child = iso_load_child(parent_xy);
    let clip_cov = iso_load_clip_cov(parent_xy);
    if clip_cov <= 0.0 {
        return backdrop;
    }
    let composed = iso_blend_mix_compose(backdrop, child, u_iso.params.x, u_iso.params.y);
    return mix(backdrop, composed, clip_cov);
}

// 零快照快路径（硬件 PremultipliedSrcOver 或仅限 UNORM 目标的 One/One/Add）。
@fragment
fn fs_iso_direct(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let parent_xy = frag_pos.xy;
    let clip_cov = iso_load_clip_cov(parent_xy);
    if clip_cov <= 0.0 {
        discard;
    }
    let out_pm = iso_load_child(parent_xy) * clip_cov;
    if out_pm.a <= 0.0 && max(out_pm.r, max(out_pm.g, out_pm.b)) <= 0.0 {
        discard;
    }
    return out_pm;
}

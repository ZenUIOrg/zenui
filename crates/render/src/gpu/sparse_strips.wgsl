// ============================================================================
// Tier-1 内联 SparseStrips 矢量渲染核心（与 Tier-0 SDF 共享同一有序 RenderPass 与 @group(0) ABI）
//
// 严格遵守 ADR-0095 / ADR-0096 AOT 契约：
// - 24 字节紧凑 GpuStrip 实例（xy:u16x2, wh:u16x2, alpha_offset, paint_idx_and_kind, clip_slot_and_flags, layer_meta）；
// - 只读存储缓冲（HLSL 下沉 ByteAddressBuffer RAW SRV），零 arrayLength() 调用，所有索引由 CPU/片段边界夹紧保证在界；
// - 1D FP16 梯度 LUT（Rgba16Float 2D 纹理）经 textureLoad 零采样器读取，精确保留硬停靠色标与 FP16 精度。
// ============================================================================

@group(1) @binding(0)
var<storage, read> ss_alphas: array<u32>;

@group(1) @binding(1)
var<storage, read> ss_paints: array<vec4<u32>>;

@group(1) @binding(2)
var t_grad_lut: texture_2d<f32>;

@group(1) @binding(3)
var<storage, read> ss_clip_slots: array<vec4<f32>>;

const SS_PAINT_SOLID_INLINE: u32 = 0u;
const SS_PAINT_SOLID_F32: u32 = 1u;
const SS_PAINT_LINEAR_GRAD: u32 = 2u;
const SS_PAINT_RADIAL_GRAD: u32 = 3u;
const SS_PAINT_SWEEP_GRAD: u32 = 4u;
const SS_PAINT_BLURRED_RRECT: u32 = 5u;
const SS_PAINT_IMAGE: u32 = 6u;

const SS_FLAG_DENSE: u32 = 1u;
const SS_GRAD_FLAG_CONSTANT: u32 = 1u << 21u;

const SS_EXTEND_PAD: u32 = 0u;
const SS_EXTEND_REPEAT: u32 = 1u;
const SS_EXTEND_REFLECT: u32 = 2u;

const SS_RADIAL_WELL_BEHAVED: u32 = 0u;
const SS_RADIAL_STRIP: u32 = 1u;
const SS_RADIAL_FOCAL_ON_CIRCLE: u32 = 2u;
const SS_RADIAL_FOCAL: u32 = 3u;

const SS_TWO_PI: f32 = 6.283185307179586;
const SS_NEARLY_ZERO: f32 = 1.0 / 4096.0;

struct StripVsIn {
    @builtin(vertex_index) vi: u32,
    // [xy (u16x2), wh (u16x2), alpha_offset, paint_idx_and_kind]
    @location(0) packed0: vec4<u32>,
    // [clip_slot_and_flags, layer_meta]
    @location(1) packed1: vec2<u32>,
};

struct StripVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_xy: vec2<f32>,
    @interpolate(flat)
    @location(1) alpha_offset: u32,
    @interpolate(flat)
    @location(2) paint_idx_and_kind: u32,
    @interpolate(flat)
    @location(3) clip_slot_and_flags: u32,
    @interpolate(flat)
    @location(4) layer_meta: u32,
    @interpolate(flat)
    @location(5) max_lx: u32,
};

@vertex
fn vs_sparse_strip(in: StripVsIn) -> StripVsOut {
    let sx = f32(in.packed0.x & 0xffffu);
    let sy = f32((in.packed0.x >> 16u) & 0xffffu);
    let sw_u = in.packed0.y & 0xffffu;
    let sw = f32(sw_u);
    let sh = f32((in.packed0.y >> 16u) & 0xffffu);

    let cx = f32(in.vi & 1u);
    let cy = f32((in.vi >> 1u) & 1u);
    let local_xy = vec2<f32>(cx * sw, cy * sh);
    let target_px = vec2<f32>(sx, sy) + local_xy;

    var out: StripVsOut;
    out.position = px_to_ndc(target_px);
    out.local_xy = local_xy;
    out.alpha_offset = in.packed0.z;
    out.paint_idx_and_kind = in.packed0.w;
    out.clip_slot_and_flags = in.packed1.x;
    out.layer_meta = in.packed1.y;
    out.max_lx = select(0u, sw_u - 1u, sw_u > 0u);
    return out;
}

fn ss_extend_normalized(t: f32, mode: u32) -> f32 {
    if mode == SS_EXTEND_PAD {
        return clamp(t, 0.0, 1.0);
    }
    if mode == SS_EXTEND_REPEAT {
        return fract(t);
    }
    return abs(t - 2.0 * round(0.5 * t));
}

fn ss_sample_grad_lut(t_raw: f32, extend_mode: u32, lut_start: u32, lut_width: u32) -> vec4<f32> {
    let ct = ss_extend_normalized(t_raw, extend_mode);
    let max_idx = select(0u, lut_width - 1u, lut_width > 0u);
    let offset = min(u32(ct * f32(max_idx)), max_idx);
    let flat = lut_start + offset;
    let width_bits = u_vp.params.z;
    let width_mask = (1u << width_bits) - 1u;
    let dims = textureDimensions(t_grad_lut);
    let max_y = max(i32(dims.y) - 1, 0);
    let coord = vec2<i32>(i32(flat & width_mask), min(i32(flat >> width_bits), max_y));
    return textureLoad(t_grad_lut, coord, 0);
}

fn ss_apply_affine(v0: vec4<u32>, v1: vec4<u32>, pos: vec2<f32>) -> vec2<f32> {
    let m = mat2x2<f32>(
        vec2<f32>(bitcast<f32>(v0.x), bitcast<f32>(v0.y)),
        vec2<f32>(bitcast<f32>(v0.z), bitcast<f32>(v0.w)),
    );
    let t = vec2<f32>(bitcast<f32>(v1.x), bitcast<f32>(v1.y));
    return m * pos + t;
}

fn ss_xy_to_unit_angle(x: f32, y: f32) -> f32 {
    let xabs = abs(x);
    let yabs = abs(y);
    let slope = min(xabs, yabs) / max(xabs, yabs);
    let s = slope * slope;
    var phi = slope
        * (0.15912117063999176025390625
            + s
            * (-5.185396969318389892578125e-2
                + s
                * (2.476101927459239959716796875e-2
                    + s * (-7.0547382347285747528076171875e-3))));
    phi = select(phi, 0.25 - phi, xabs < yabs);
    phi = select(phi, 0.5 - phi, x < 0.0);
    phi = select(phi, 1.0 - phi, y < 0.0);
    phi = select(phi, 0.0, phi != phi);
    return phi;
}

fn ss_erf7(x: f32) -> f32 {
    let y = clamp(x * 1.1283791671, -100.0, 100.0);
    let yy = y * y;
    let z = y + (0.24295 + (0.03395 + 0.0104 * yy) * yy) * (y * yy);
    return z / sqrt(1.0 + z * z);
}

fn ss_eval_strip_and_clip_cov(in: StripVsOut) -> f32 {
    let flags = (in.clip_slot_and_flags >> 16u) & 0xffffu;
    var cov = 1.0;
    if (flags & SS_FLAG_DENSE) == 0u {
        let lx = min(u32(max(floor(in.local_xy.x), 0.0)), in.max_lx);
        let ly = min(u32(max(floor(in.local_xy.y), 0.0)), 3u);
        let word = ss_alphas[in.alpha_offset + lx];
        cov = f32((word >> (ly * 8u)) & 0xffu) * (1.0 / 255.0);
    }
    let clip_slot = in.clip_slot_and_flags & 0xffffu;
    if clip_slot != 0u {
        let base = (clip_slot - 1u) * 2u;
        let s0 = ss_clip_slots[base];
        let s1 = ss_clip_slots[base + 1u];
        let scene_px = in.position.xy + u_vp.origin_clip_offset.xy;
        if scene_px.x < s0.x
            || scene_px.y < s0.y
            || scene_px.x >= (s0.x + s1.x)
            || scene_px.y >= (s0.y + s1.y)
        {
            cov = 0.0;
        } else {
            let tex_xy = vec2<i32>(floor(scene_px + s0.zw));
            cov = cov * clamp(textureLoad(t_clip_mask, tex_xy, 0).r, 0.0, 1.0);
        }
    }
    cov = cov * active_clip_mask_coverage(in.position.xy);
    return cov;
}

fn ss_eval_non_image_paint(in: StripVsOut) -> vec4<f32> {
    let kind = (in.paint_idx_and_kind >> 28u) & 0xfu;
    let pidx = in.paint_idx_and_kind & 0x0fffffffu;
    let scene_px = in.position.xy + u_vp.origin_clip_offset.xy;

    let to_linear = target_is_linear_fp16();
    if kind == SS_PAINT_SOLID_INLINE {
        let straight = unpack4x8unorm(in.layer_meta);
        let rgb = select(straight.rgb, srgb_to_linear_vec3(straight.rgb), to_linear);
        return vec4<f32>(rgb * straight.a, straight.a);
    }
    if kind == SS_PAINT_SOLID_F32 {
        let v0 = ss_paints[pidx];
        let pm = vec4<f32>(
            bitcast<f32>(v0.x),
            bitcast<f32>(v0.y),
            bitcast<f32>(v0.z),
            bitcast<f32>(v0.w),
        );
        return select(pm, premul_srgb_to_linear(pm), to_linear);
    }
    if kind == SS_PAINT_LINEAR_GRAD {
        let v0 = ss_paints[pidx];
        let v1 = ss_paints[pidx + 1u];
        let grad_xy = ss_apply_affine(v0, v1, scene_px);
        let lut_width = v1.w & 0xffffu;
        let extend_mode = (v1.w >> 16u) & 3u;
        let pm = ss_sample_grad_lut(grad_xy.x + 0.00001, extend_mode, v1.z, lut_width);
        return select(pm, premul_srgb_to_linear(pm), to_linear);
    }
    if kind == SS_PAINT_RADIAL_GRAD {
        let v0 = ss_paints[pidx];
        let v1 = ss_paints[pidx + 1u];
        let v2 = ss_paints[pidx + 2u];
        let gp = ss_apply_affine(v0, v1, scene_px);
        let lut_width = v1.w & 0xffffu;
        let extend_mode = (v1.w >> 16u) & 3u;
        let radial_kind = (v1.w >> 18u) & 3u;
        let negate_root = ((v1.w >> 20u) & 1u) != 0u;
        let param = bitcast<f32>(v2.x);
        let scale = bitcast<f32>(v2.y);
        let bias = bitcast<f32>(v2.z);

        var t = 0.0;
        var valid = true;
        if radial_kind == SS_RADIAL_WELL_BEHAVED {
            t = sqrt(gp.x * gp.x + gp.y * gp.y) - gp.x * param;
        } else if radial_kind == SS_RADIAL_STRIP {
            let p1 = param - gp.y * gp.y;
            valid = p1 >= 0.0;
            t = gp.x + sqrt(max(p1, 0.0));
        } else if radial_kind == SS_RADIAL_FOCAL_ON_CIRCLE {
            t = gp.x + (gp.y * gp.y) / select(1.0, gp.x, gp.x != 0.0);
            valid = (t >= 0.0) && (gp.x != 0.0);
        } else {
            let disc = gp.x * gp.x - gp.y * gp.y;
            let root = sqrt(max(disc, 0.0));
            t = select(root, -root, negate_root) - gp.x * param;
            valid = (disc >= 0.0) && (t >= 0.0);
        }
        if !valid {
            return vec4<f32>(0.0);
        }
        let t_final = scale * t + bias;
        let pm = ss_sample_grad_lut(t_final, extend_mode, v1.z, lut_width);
        return select(pm, premul_srgb_to_linear(pm), to_linear);
    }
    if kind == SS_PAINT_SWEEP_GRAD {
        let v0 = ss_paints[pidx];
        let v1 = ss_paints[pidx + 1u];
        let v2 = ss_paints[pidx + 2u];
        let gp_raw = ss_apply_affine(v0, v1, scene_px);
        let gp = select(gp_raw, vec2<f32>(0.0), abs(gp_raw) < vec2<f32>(SS_NEARLY_ZERO));
        let angle = ss_xy_to_unit_angle(gp.x, gp.y) * SS_TWO_PI;
        let start_angle = bitcast<f32>(v2.x);
        let inv_delta = bitcast<f32>(v2.y);
        let lut_width = v1.w & 0xffffu;
        let extend_mode = (v1.w >> 16u) & 3u;
        let t_val = (angle - start_angle) * inv_delta;
        let pm = ss_sample_grad_lut(t_val, extend_mode, v1.z, lut_width);
        return select(pm, premul_srgb_to_linear(pm), to_linear);
    }
    if kind == SS_PAINT_BLURRED_RRECT {
        let v0 = ss_paints[pidx];
        let v1 = ss_paints[pidx + 1u];
        let v2 = ss_paints[pidx + 2u];
        let v3 = ss_paints[pidx + 3u];
        let v4 = ss_paints[pidx + 4u];
        let local_xy = ss_apply_affine(v0, v1, scene_px);
        let raw_pm = unpack4x8unorm(v1.z);
        let color_pm = select(raw_pm, premul_srgb_to_linear(raw_pm), to_linear);
        let invert = v1.w;
        let exponent = bitcast<f32>(v2.x);
        let recip_exponent = bitcast<f32>(v2.y);
        let scale = bitcast<f32>(v2.z);
        let std_dev_inv = bitcast<f32>(v2.w);
        let min_edge = bitcast<f32>(v3.x);
        let w = bitcast<f32>(v3.y);
        let h = bitcast<f32>(v3.z);
        let r1 = bitcast<f32>(v3.w);
        let width = bitcast<f32>(v4.x);
        let height = bitcast<f32>(v4.y);

        let y = local_xy.y - 0.5 * height;
        let y0 = r1 + abs(y) - 0.5 * h;
        let y1 = max(y0, 0.0);

        let x = local_xy.x - 0.5 * width;
        let x0 = r1 + abs(x) - 0.5 * w;
        let x1 = max(x0, 0.0);

        let d_pos = pow(pow(x1, exponent) + pow(y1, exponent), recip_exponent);
        let d_neg = min(max(x0, y0), 0.0);
        let d = d_pos + d_neg - r1;
        let blur_cov = scale * (ss_erf7(std_dev_inv * (min_edge + d)) - ss_erf7(std_dev_inv * d));
        let alpha = select(blur_cov, 1.0 - blur_cov, invert != 0u);
        return color_pm * clamp(alpha, 0.0, 1.0);
    }
    return vec4<f32>(0.0);
}

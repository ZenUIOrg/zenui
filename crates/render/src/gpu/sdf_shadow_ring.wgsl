// ============================================================================
// Pipeline 2: 闭式单调包含锐利环阴影（`ring-*` / `C ⊆ S` / `S ⊆ C` / 矩形平移外阴影）
// ============================================================================

struct ShadowVsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) shadow_bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) cutout_bounds: vec4<f32>,
    @location(3) cutout_radii: vec4<f32>,
    @location(4) color: vec4<f32>,
    // [sigma, pad_px, flags (0.0 = monotone rounded, 1.0 = rect-rect diff), 0.0]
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

@fragment
fn fs_shadow_ring(in: ShadowVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let cc_start = in.clip_chain.x;
    let cc_count = in.clip_chain.y;
    var diff_cov: f32;
    if in.params.z > 0.5 {
        // 无圆角轴对齐矩形阴影精确集合差：`Area((S \ C) ∩ ClipChain ∩ pixel)`。
        let sx0 = max(in.shadow_bounds.x, in.clip_rect.x);
        let sy0 = max(in.shadow_bounds.y, in.clip_rect.y);
        let sx1 = min(in.shadow_bounds.z, in.clip_rect.z);
        let sy1 = min(in.shadow_bounds.w, in.clip_rect.w);
        let s_rect = vec4<f32>(sx0, sy0, sx1, sy1);
        let s_cov = clip_chain_only_coverage(pos, s_rect, cc_start, cc_count);
        let ov_rect = vec4<f32>(
            max(sx0, in.cutout_bounds.x),
            max(sy0, in.cutout_bounds.y),
            min(sx1, in.cutout_bounds.z),
            min(sy1, in.cutout_bounds.w),
        );
        let ov_cov = clip_chain_only_coverage(pos, ov_rect, cc_start, cc_count);
        diff_cov = clamp(s_cov - ov_cov, 0.0, 1.0);
    } else {
        // 单调包含（`C ⊆ S` 或 `S ⊆ C`）：测度可加性保证 `Area((S \ C) ∩ ClipChain) == Area(S ∩ ClipChain) - Area(C ∩ ClipChain)`。
        let cov_s = shape_coverage_with_clip_chain(
            pos,
            in.shadow_bounds,
            in.clip_rect,
            in.shadow_radii,
            in.shadow_radii,
            vec4<f32>(2.0),
            cc_start,
            cc_count,
        );
        if cov_s <= 0.0 {
            discard;
        }
        let cov_c = shape_coverage_with_clip_chain(
            pos,
            in.cutout_bounds,
            in.clip_rect,
            in.cutout_radii,
            in.cutout_radii,
            vec4<f32>(2.0),
            cc_start,
            cc_count,
        );
        diff_cov = clamp(cov_s - cov_c, 0.0, 1.0);
    }
    let alpha = diff_cov * active_clip_mask_coverage(pos) * in.color.a;
    if alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * alpha, alpha);
}

// ============================================================================
// Pipeline 9: 原生 2D 图像与外部纹理采样管线（精确四角解析圆角裁剪 + source_crop 夹紧 + 朝向/Alpha 约定）
// ============================================================================

@group(1) @binding(0)
var t_image: texture_2d<f32>;

@group(1) @binding(1)
var s_nearest: sampler;

@group(1) @binding(2)
var s_linear: sampler;

@group(1) @binding(3)
var s_trilinear: sampler;

struct ImageVsIn {
    @builtin(vertex_index) vi: u32,
    // 物理像素绘制几何框 [x0, y0, x1, y1]（`intersect(dest, content)`）
    @location(0) bounds: vec4<f32>,
    // 物理像素外部裁剪框 [cx0, cy0, cx1, cy1]
    @location(1) clip_rect: vec4<f32>,
    // 内容盒物理边界 [bx0, by0, bx1, by1]（用于精确四角解析圆角裁剪）
    @location(2) content_bounds: vec4<f32>,
    // 四角物理圆角半径 [tl, tr, br, bl]
    @location(3) radii: vec4<f32>,
    // 归一化源 UV 区间 [u0, v0, u1, v1]（含 `object-fit` 与 `source_crop`）
    @location(4) uv_rect: vec4<f32>,
    // [filter_mode (0=Nearest, 1=LinearMip0 [防 source_crop 渗色], 2=Trilinear), alpha_mode (0=Premul, 1=Straight, 2=Opaque; +4.0 表示源纹理已是线性 FP16), orientation (0=TL,1=BL,2=R90,3=R180,4=R270), opacity]
    @location(5) params: vec4<f32>,
    // 半纹素 UV 夹紧边界 [min_u, min_v, max_u, max_v]，防止双线性采样越出 `source_crop`
    @location(6) uv_clamp: vec4<f32>,
    // 四角垂直圆角半径 [tl, tr, br, bl]
    @location(7) radii_y: vec4<f32>,
    // [clip_chain_start, clip_chain_count, pack_p(tl, tr), pack_p(br, bl)]
    @location(8) shape_clip: vec4<u32>,
};

struct ImageVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_uv: vec2<f32>,
    @location(1) bounds: vec4<f32>,
    @location(2) clip_rect: vec4<f32>,
    @location(3) content_bounds: vec4<f32>,
    @location(4) radii: vec4<f32>,
    @location(5) uv_rect: vec4<f32>,
    @location(6) params: vec4<f32>,
    @location(7) uv_clamp: vec4<f32>,
    @location(8) radii_y: vec4<f32>,
    @interpolate(flat)
    @location(9) shape_clip: vec4<u32>,
};

@vertex
fn vs_image(in: ImageVsIn) -> ImageVsOut {
    let bx0 = floor(max(in.bounds.x, in.clip_rect.x)) - 1.0;
    let by0 = floor(max(in.bounds.y, in.clip_rect.y)) - 1.0;
    let bx1 = ceil(min(in.bounds.z, in.clip_rect.z)) + 1.0;
    let by1 = ceil(min(in.bounds.w, in.clip_rect.w)) + 1.0;

    let sx = f32(in.vi & 1u);
    let sy = f32((in.vi >> 1u) & 1u);
    let px = vec2<f32>(mix(bx0, bx1, sx), mix(by0, by1, sy));

    let bw = max(in.bounds.z - in.bounds.x, 1e-6);
    let bh = max(in.bounds.w - in.bounds.y, 1e-6);

    var out: ImageVsOut;
    out.position = px_to_ndc(px);
    out.local_uv = vec2<f32>((px.x - in.bounds.x) / bw, (px.y - in.bounds.y) / bh);
    out.bounds = in.bounds;
    out.clip_rect = in.clip_rect;
    out.content_bounds = in.content_bounds;
    out.radii = in.radii;
    out.uv_rect = in.uv_rect;
    out.params = in.params;
    out.uv_clamp = in.uv_clamp;
    out.radii_y = in.radii_y;
    out.shape_clip = in.shape_clip;
    return out;
}

fn orient_uv(uv: vec2<f32>, orientation: f32) -> vec2<f32> {
    if orientation < 0.5 {
        return uv;
    }
    if orientation < 1.5 {
        // BottomLeft
        return vec2<f32>(uv.x, 1.0 - uv.y);
    }
    if orientation < 2.5 {
        // Rotate90（顺时针 90°）
        return vec2<f32>(uv.y, 1.0 - uv.x);
    }
    if orientation < 3.5 {
        // Rotate180
        return vec2<f32>(1.0 - uv.x, 1.0 - uv.y);
    }
    // Rotate270（顺时针 270°）
    return vec2<f32>(1.0 - uv.y, uv.x);
}

@fragment
fn fs_image(in: ImageVsOut) -> @location(0) vec4<f32> {
    let eff_clip = vec4<f32>(
        max(in.bounds.x, in.clip_rect.x),
        max(in.bounds.y, in.clip_rect.y),
        min(in.bounds.z, in.clip_rect.z),
        min(in.bounds.w, in.clip_rect.w),
    );
    let corner_p = unpack_corner_p(in.shape_clip.zw);
    let cov = shape_coverage_with_clip_chain(
        in.position.xy,
        in.content_bounds,
        eff_clip,
        in.radii,
        in.radii_y,
        corner_p,
        in.shape_clip.x,
        in.shape_clip.y,
    )
        * clamp(in.params.w, 0.0, 1.0)
        * active_clip_mask_coverage(in.position.xy);

    let o_uv = orient_uv(clamp(in.local_uv, vec2<f32>(0.0), vec2<f32>(1.0)), in.params.z);
    let raw_uv = mix(in.uv_rect.xy, in.uv_rect.zw, o_uv);
    let clamped_uv = clamp(raw_uv, in.uv_clamp.xy, in.uv_clamp.zw);

    // 三条采样均位于一致控制流内，满足 WGSL 隐式导数一致性校验；
    // `Nearest`（`pixelated`/`crisp-edges`）与 `source_crop`（`LinearMip0`）固定取 mip 0，避免采样降采样均色 mip 或邻域渗色。
    let s_near = textureSampleLevel(t_image, s_nearest, clamped_uv, 0.0);
    let s_lin0 = textureSampleLevel(t_image, s_linear, clamped_uv, 0.0);
    let s_tri = textureSample(t_image, s_trilinear, clamped_uv);
    let texel = select(
        s_near,
        select(s_lin0, s_tri, in.params.x >= 1.5),
        in.params.x > 0.5,
    );

    if cov <= 0.0 {
        discard;
    }

    let source_is_linear = in.params.y >= 3.5;
    let alpha_mode = select(in.params.y, in.params.y - 4.0, source_is_linear);
    let target_linear = target_is_linear_fp16();
    let decode_srgb = target_linear && !source_is_linear;
    let encode_srgb = !target_linear && source_is_linear;

    var pm: vec4<f32>;
    if alpha_mode < 0.5 {
        // Premultiplied
        if decode_srgb {
            pm = premul_srgb_to_linear(texel);
        } else if encode_srgb {
            if texel.a <= 1e-6 {
                pm = vec4<f32>(0.0, 0.0, 0.0, 0.0);
            } else {
                let straight = texel.rgb / texel.a;
                pm = vec4<f32>(linear_to_srgb_vec3(straight) * texel.a, texel.a);
            }
        } else {
            pm = texel;
        }
    } else if alpha_mode < 1.5 {
        // Straight
        let rgb = select(
            select(texel.rgb, srgb_to_linear_vec3(texel.rgb), decode_srgb),
            linear_to_srgb_vec3(texel.rgb),
            encode_srgb,
        );
        pm = vec4<f32>(rgb * texel.a, texel.a);
    } else {
        // Opaque
        let rgb = select(
            select(texel.rgb, srgb_to_linear_vec3(texel.rgb), decode_srgb),
            linear_to_srgb_vec3(texel.rgb),
            encode_srgb,
        );
        pm = vec4<f32>(rgb, 1.0);
    }

    let out_rgba = pm * cov;
    if out_rgba.a <= 0.0 && max(out_rgba.r, max(out_rgba.g, out_rgba.b)) <= 0.0 {
        discard;
    }
    return out_rgba;
}

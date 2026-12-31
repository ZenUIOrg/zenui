//! Spandrel 卷积分解阴影 `96×96×32 R16Float` 3D LUT 烘焙、GPU 资源与离线精度校验（`#![forbid(unsafe_code)]`）。
//!
//! 对满足 CSS 叠角缩减且四角圆弧互斥的各向同性圆角矩形，高斯模糊覆盖率精确分解为：
//! `(G_σ * RRect)(p) = (G_σ * R)(p) - Σ_{c ∈ {TL,TR,BR,BL}} Φ(u_c / σ, v_c / σ, r_c / σ)`。
//! - `r / σ <= 4.0`：`96×96×32 R16Float`（576 KiB）3D LUT 经半纹素中心重映射三线性采样；
//! - `r / σ > 4.0`（或后端不支持 `R16Float` 线性滤波时全范围回退）：先做八分象限对称交换
//!   `if u > v { swap(u, v) }` 消除 `y = 0` 切线奇异斜率，再执行局部 10 点 Gauss-Legendre 求积（`GL10`）。
//!
//! 3D LUT 采用按切片可分离矩阵点积 + `OnceLock` 进程级缓存，首次命中模糊阴影时惰性烘焙约 1–2 ms，
//! 零二进制静态体积膨胀；离线校验门禁覆盖单角、4 角小盒与 `r / σ = 4.0` 接缝全项 `< 0.25 LSB`。

use std::sync::{Arc, OnceLock};

use zenui_gpu::{
    AddressMode, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, BindingSlotKind, Extent3d, FilterMode, Origin3d, RenderDevice,
    SamplerDescriptor, SamplerId, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureDimension,
    TextureFormat, TextureId, TextureUsages, TextureViewDescriptor, TextureViewId,
};

use super::PlatformDevice;

/// 3D LUT 的 `u` / `v` 轴纹素尺寸。
pub(crate) const SPANDREL_LUT_UV_DIM: u32 = 96;
/// 3D LUT 的 `r / σ` 轴切片数。
pub(crate) const SPANDREL_LUT_R_DIM: u32 = 32;
/// 3D LUT 覆盖的最大归一化圆角半径 `r / σ`。
pub(crate) const SPANDREL_LUT_MAX_R: f32 = 4.0;
/// 活性高斯截断半径（单位 `σ`）；超出 `[-3.5, r/σ + 3.5]` 贡献 `< 0.06 LSB`。
pub(crate) const SPANDREL_REACH_SIGMA: f32 = 3.5;
/// 烘焙后 `96×96×32 R16Float` 3D LUT 的精确字节数（576 KiB）。
pub(crate) const SPANDREL_LUT_BYTE_LEN: usize = (SPANDREL_LUT_UV_DIM as usize)
    * (SPANDREL_LUT_UV_DIM as usize)
    * (SPANDREL_LUT_R_DIM as usize)
    * 2;

const INV_SQRT_2: f64 = std::f64::consts::FRAC_1_SQRT_2;
const INV_SQRT_2PI: f64 = 0.398_942_280_401_432_7;
const INV_SQRT_PI: f64 = 0.564_189_583_547_756_3;

/// 10 点 Gauss-Legendre 正半轴节点与权重（与 `sdf_shadow_blur.wgsl` 严格逐项同源）。
#[cfg(test)]
pub(crate) const GL10_POS_NODES: [f32; 5] = [
    0.148_874_34,
    0.433_395_4,
    0.679_409_56,
    0.865_063_37,
    0.973_906_5,
];
#[cfg(test)]
pub(crate) const GL10_POS_WEIGHTS: [f32; 5] = [
    0.295_524_2,
    0.269_266_72,
    0.219_086_36,
    0.149_451_35,
    0.066_671_34,
];

/// GPU 侧 3D LUT 纹理、视图、三线性采样器与绑定组（严格子先父后析构）。
pub(super) struct SpandrelLutGpu {
    device: PlatformDevice,
    texture: TextureId,
    view: TextureViewId,
    sampler: SamplerId,
    bind_group: BindGroupId,
}

impl Drop for SpandrelLutGpu {
    fn drop(&mut self) {
        self.device.destroy_bind_group(self.bind_group);
        self.device.destroy_sampler(self.sampler);
        self.device.destroy_texture_view(self.view);
        self.device.destroy_texture(self.texture);
    }
}

impl SpandrelLutGpu {
    /// 创建供 `sdf_shadow_blur.wgsl`（LUT 变体）使用的 `@group(1)` 布局。
    pub(super) fn create_bind_group_layout(device: &impl RenderDevice) -> BindSlotLayoutId {
        device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui spandrel 3d lut bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture3d { filterable: true },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Sampler,
                    },
                ],
            })
            .expect("spandrel 3d lut bind slot layout")
    }

    /// 惰性上传进程级缓存的 `96×96×32 R16Float` 3D LUT 至 GPU。
    pub(super) fn new(device: &PlatformDevice, bgl: BindSlotLayoutId) -> Self {
        let bytes = baked_spandrel_lut_bytes();
        let texture = device
            .create_texture(&TextureDescriptor {
                label: Some("zenui spandrel 3d lut r16f"),
                size: Extent3d::d3(SPANDREL_LUT_UV_DIM, SPANDREL_LUT_UV_DIM, SPANDREL_LUT_R_DIM),
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D3,
                format: TextureFormat::R16Float,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            })
            .expect("spandrel 3d lut texture");
        device
            .write_texture_region(
                TextureCopyOrigin {
                    texture,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                bytes.as_slice(),
                TextureDataLayout {
                    offset: 0,
                    bytes_per_row: SPANDREL_LUT_UV_DIM * 2,
                    rows_per_image: Some(SPANDREL_LUT_UV_DIM),
                },
                Extent3d::d3(SPANDREL_LUT_UV_DIM, SPANDREL_LUT_UV_DIM, SPANDREL_LUT_R_DIM),
            )
            .expect("spandrel 3d lut upload");
        let view = device
            .create_texture_view(
                texture,
                &TextureViewDescriptor {
                    label: Some("zenui spandrel 3d lut view"),
                    dimension: Some(TextureDimension::D3),
                    format: None,
                },
            )
            .expect("spandrel 3d lut view");
        let sampler = device
            .create_sampler(&SamplerDescriptor {
                label: Some("zenui spandrel 3d lut linear sampler"),
                address_mode_u: AddressMode::ClampToEdge,
                address_mode_v: AddressMode::ClampToEdge,
                address_mode_w: AddressMode::ClampToEdge,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: FilterMode::Nearest,
            })
            .expect("spandrel 3d lut sampler");
        let bind_group = device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui spandrel 3d lut bg"),
                layout: bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::TextureView(view),
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::Sampler(sampler),
                    },
                ],
            })
            .expect("spandrel 3d lut bg");
        Self {
            device: device.clone(),
            texture,
            view,
            sampler,
            bind_group,
        }
    }

    #[inline]
    pub(super) const fn bind_group(&self) -> BindGroupId {
        self.bind_group
    }
}

/// 返回进程级单例缓存的 `96×96×32 R16Float`（小端字节序）3D LUT 数据。
pub(crate) fn baked_spandrel_lut_bytes() -> &'static Arc<Vec<u8>> {
    static LUT: OnceLock<Arc<Vec<u8>>> = OnceLock::new();
    LUT.get_or_init(|| Arc::new(bake_spandrel_lut_r16f()))
}

/// 烘焙 `96×96×32 R16Float` 3D LUT（端点含边界网格，每片利用 `Φ(u,v,r)=Φ(v,u,r)` 对称性与可分离矩阵点积）。
fn bake_spandrel_lut_r16f() -> Vec<u8> {
    let n_uv = SPANDREL_LUT_UV_DIM as usize;
    let n_r = SPANDREL_LUT_R_DIM as usize;
    let mut out = vec![0u8; SPANDREL_LUT_BYTE_LEN];

    // 48 点 Gauss-Legendre 配合 `t = s^2` 去奇异代换，在 `r/σ ∈ [0, 4]` 上可达 ~1e-14 精度。
    const M: usize = 48;
    let (gl_x, gl_w) = gauss_legendre_nodes_weights(M);
    let mut grid = vec![0.0_f64; n_uv];
    let mut a_mat = vec![0.0_f64; n_uv * M];
    let mut b_mat = vec![0.0_f64; n_uv * M];

    // `k == 0` 对应 `r/σ = 0`，弓形面积恒为 0，保持初始全零。
    for k in 1..n_r {
        let r = f64::from(SPANDREL_LUT_MAX_R) * (k as f64) / ((n_r - 1) as f64);
        let span = r + 2.0 * f64::from(SPANDREL_REACH_SIGMA);
        for (i, slot) in grid.iter_mut().enumerate() {
            *slot = -f64::from(SPANDREL_REACH_SIGMA) + span * (i as f64) / ((n_uv - 1) as f64);
        }

        let s_hi = r.sqrt();
        let half_s = 0.5 * s_hi;
        let mut t_nodes = [0.0_f64; M];
        let mut x_max_nodes = [0.0_f64; M];
        let mut jacobian_w = [0.0_f64; M];
        for q in 0..M {
            let s = half_s * (gl_x[q] + 1.0);
            let t = s * s;
            let d = r - t;
            let rad = (t * (2.0 * r - t)).max(0.0).sqrt();
            let x_max = (d * d) / (r + rad).max(1e-12);
            t_nodes[q] = t;
            x_max_nodes[q] = x_max;
            jacobian_w[q] = half_s * gl_w[q] * (2.0 * s) * INV_SQRT_2PI;
        }

        for j in 0..n_uv {
            let v = grid[j];
            let row_a = &mut a_mat[j * M..(j + 1) * M];
            for q in 0..M {
                let dv = v - t_nodes[q];
                row_a[q] = jacobian_w[q] * (-0.5 * dv * dv).exp();
            }
        }
        for i in 0..n_uv {
            let u = grid[i];
            let row_b = &mut b_mat[i * M..(i + 1) * M];
            for q in 0..M {
                row_b[q] = gauss_cdf_diff_f64(u * INV_SQRT_2, (u - x_max_nodes[q]) * INV_SQRT_2);
            }
        }

        let slice_off = k * n_uv * n_uv;
        for j in 0..n_uv {
            let row_a = &a_mat[j * M..(j + 1) * M];
            for i in j..n_uv {
                let row_b = &b_mat[i * M..(i + 1) * M];
                let mut sum = 0.0_f64;
                for q in 0..M {
                    sum += row_a[q] * row_b[q];
                }
                let bits = f32_to_f16_bits(sum.clamp(0.0, 1.0) as f32).to_le_bytes();
                let idx_ij = (slice_off + j * n_uv + i) * 2;
                out[idx_ij] = bits[0];
                out[idx_ij + 1] = bits[1];
                if i != j {
                    let idx_ji = (slice_off + i * n_uv + j) * 2;
                    out[idx_ji] = bits[0];
                    out[idx_ji + 1] = bits[1];
                }
            }
        }
    }
    out
}

/// 精确计算 `n` 点 Gauss-Legendre 在 `[-1, 1]` 上的节点与权重（Newton-Raphson 收敛至 `< 1e-15`）。
fn gauss_legendre_nodes_weights(n: usize) -> (Vec<f64>, Vec<f64>) {
    let mut nodes = vec![0.0_f64; n];
    let mut weights = vec![0.0_f64; n];
    let half = n.div_ceil(2);
    let nf = n as f64;
    for i in 0..half {
        let mut x = (std::f64::consts::PI * ((i as f64) + 0.75) / (nf + 0.5)).cos();
        let mut dp = 0.0_f64;
        for _ in 0..12 {
            let mut p0 = 1.0_f64;
            let mut p1 = x;
            for k in 2..=n {
                let kf = k as f64;
                let pk = ((2.0 * kf - 1.0) * x * p1 - (kf - 1.0) * p0) / kf;
                p0 = p1;
                p1 = pk;
            }
            dp = nf * (x * p1 - p0) / (x * x - 1.0);
            let dx = p1 / dp;
            x -= dx;
            if dx.abs() < 1e-15 {
                break;
            }
        }
        let w = 2.0 / ((1.0 - x * x) * dp * dp);
        nodes[i] = -x;
        nodes[n - 1 - i] = x;
        weights[i] = w;
        weights[n - 1 - i] = w;
    }
    (nodes, weights)
}

/// 高精度 `f64` `erfc(x)`（`x >= 0`）：小自变量用无符号交替级数求 `erf`，大自变量用 Lentz 连分式，精度 `< 1e-15`。
fn erfc_pos_f64(x: f64) -> f64 {
    if x <= 0.0 {
        return 1.0;
    }
    if x <= 3.5 {
        let x2 = x * x;
        let two_x2 = 2.0 * x2;
        let mut term = x;
        let mut sum = x;
        for k in 1..128 {
            term *= two_x2 / ((2 * k + 1) as f64);
            sum += term;
            if term <= sum * 1e-16 {
                break;
            }
        }
        let erf_val = (2.0 * INV_SQRT_PI) * (-x2).exp() * sum;
        return (1.0 - erf_val).max(0.0);
    }
    // 修正 Lentz 连分式：`erfc(x) = (exp(-x^2)/sqrt(pi)) * (1 / (x + (1/2)/(x + 1/(x + (3/2)/(x + ...)))))`
    const TINY: f64 = 1e-300;
    let mut f = x;
    let mut c = f;
    let mut d = 0.0_f64;
    for k in 1..64 {
        let a = 0.5 * (k as f64);
        d = x + a * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = x + a / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        let delta = c * d;
        f *= delta;
        if (delta - 1.0).abs() < 1e-15 {
            break;
        }
    }
    (INV_SQRT_PI * (-x * x).exp() / f).max(0.0)
}

/// 无抵消计算 `0.5 * (erf(a) - erf(b))`（要求 `a >= b`）。
#[inline]
fn gauss_cdf_diff_f64(a: f64, b: f64) -> f64 {
    if a <= b {
        return 0.0;
    }
    if a >= 0.0 && b >= 0.0 {
        0.5 * (erfc_pos_f64(b) - erfc_pos_f64(a))
    } else if a <= 0.0 && b <= 0.0 {
        0.5 * (erfc_pos_f64(-a) - erfc_pos_f64(-b))
    } else {
        1.0 - 0.5 * (erfc_pos_f64(a) + erfc_pos_f64(-b))
    }
}

/// 纯安全 Rust IEEE-754 binary16（round-to-nearest-even）编码器。
pub(crate) fn f32_to_f16_bits(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x007f_ffff;

    if exp == 0xff {
        if frac == 0 {
            return sign | 0x7c00;
        }
        let payload = ((frac >> 13) as u16).max(1);
        return sign | 0x7c00 | payload;
    }

    let unbiased = exp - 127;
    if unbiased > 15 {
        return sign | 0x7c00;
    }
    if unbiased < -14 {
        if unbiased < -25 {
            return sign;
        }
        let mant = frac | 0x0080_0000;
        let shift = (-14 - unbiased) as u32 + 13;
        let half = 1u32 << (shift - 1);
        let mask = (1u32 << shift) - 1;
        let rem = mant & mask;
        let mut sub = (mant >> shift) as u16;
        if rem > half || (rem == half && (sub & 1) != 0) {
            sub += 1;
        }
        return sign | sub;
    }

    let h_exp = ((unbiased + 15) as u16) << 10;
    let rem = frac & 0x1fff;
    let mut h_frac = (frac >> 13) as u16;
    if rem > 0x1000 || (rem == 0x1000 && (h_frac & 1) != 0) {
        h_frac += 1;
        if h_frac == 0x0400 {
            return sign | (h_exp + 0x0400);
        }
    }
    sign | h_exp | h_frac
}

/// 纯安全 Rust IEEE-754 binary16 解码器（供离线 3D LUT 三线性误差校验使用）。
#[cfg(test)]
pub(crate) fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = u32::from((bits >> 10) & 0x1f);
    let frac = u32::from(bits & 0x03ff);

    if exp == 0 {
        if frac == 0 {
            return f32::from_bits(sign);
        }
        let mut m = frac;
        let mut e = 127 - 14;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03ff;
        return f32::from_bits(sign | (e << 23) | (m << 13));
    }
    if exp == 31 {
        return f32::from_bits(sign | 0x7f80_0000 | (frac << 13));
    }
    let f_exp = (exp + (127 - 15)) << 23;
    f32::from_bits(sign | f_exp | (frac << 13))
}

/// 离线真值参考：高精度 `f64` 计算单角归一化 Spandrel 卷积 `Φ(u/σ, v/σ, r/σ)`（精度 `< 1e-12`）。
#[cfg(test)]
pub(crate) fn spandrel_phi_reference_f64(u: f64, v: f64, r: f64) -> f64 {
    if r <= 0.0 {
        return 0.0;
    }
    // 同样利用对称性 `Φ(u, v, r) == Φ(v, u, r)` 确保活跃区间避开奇异端。
    let (su, sv) = if u > v { (v, u) } else { (u, v) };
    let t_lo = (sv - 7.5).max(0.0);
    let t_hi = (sv + 7.5).min(r);
    if t_hi <= t_lo {
        return 0.0;
    }
    let s_lo = t_lo.sqrt();
    let s_hi = t_hi.sqrt();
    let mid = 0.5 * (s_lo + s_hi);
    let half = 0.5 * (s_hi - s_lo);
    let (gl_x, gl_w) = gauss_legendre_nodes_weights(64);
    let mut sum = 0.0_f64;
    for q in 0..64 {
        let s = mid + half * gl_x[q];
        let t = s * s;
        let d = r - t;
        let rad = (t * (2.0 * r - t)).max(0.0).sqrt();
        let x_max = (d * d) / (r + rad).max(1e-12);
        let dv = sv - t;
        let gy = INV_SQRT_2PI * (-0.5 * dv * dv).exp();
        let ix = gauss_cdf_diff_f64(su * INV_SQRT_2, (su - x_max) * INV_SQRT_2);
        sum += gl_w[q] * (2.0 * s) * gy * ix;
    }
    (half * sum).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn erfc_pos_f32_wgsl(x: f32) -> f32 {
        let a = x.max(0.0);
        let t = 1.0 / (1.0 + 0.327_591_1 * a);
        let poly = ((((1.061_405_4 * t - 1.453_152) * t + 1.421_413_7) * t - 0.284_496_72) * t
            + 0.254_829_6)
            * t;
        (poly * (-(a * a)).exp()).max(0.0)
    }

    fn gauss_cdf_diff_f32_wgsl(a: f32, b: f32) -> f32 {
        if a <= b {
            return 0.0;
        }
        if a >= 0.0 && b >= 0.0 {
            0.5 * (erfc_pos_f32_wgsl(b) - erfc_pos_f32_wgsl(a))
        } else if a <= 0.0 && b <= 0.0 {
            0.5 * (erfc_pos_f32_wgsl(-a) - erfc_pos_f32_wgsl(-b))
        } else {
            1.0 - 0.5 * (erfc_pos_f32_wgsl(a) + erfc_pos_f32_wgsl(-b))
        }
    }

    /// 精确模拟 `sdf_shadow_blur.wgsl` 的硬件 3D LUT 半纹素中心重映射三线性采样。
    fn sample_lut_trilinear_f32(lut_bytes: &[u8], un: f32, vn: f32, rn: f32) -> f32 {
        if rn <= 0.0
            || un <= -SPANDREL_REACH_SIGMA
            || un >= rn + SPANDREL_REACH_SIGMA
            || vn <= -SPANDREL_REACH_SIGMA
            || vn >= rn + SPANDREL_REACH_SIGMA
        {
            return 0.0;
        }
        let inv_span = 1.0 / (rn + 2.0 * SPANDREL_REACH_SIGMA);
        let u_n = ((un + SPANDREL_REACH_SIGMA) * inv_span).clamp(0.0, 1.0);
        let v_n = ((vn + SPANDREL_REACH_SIGMA) * inv_span).clamp(0.0, 1.0);
        let r_n = (rn / SPANDREL_LUT_MAX_R).clamp(0.0, 1.0);

        // 与 WGSL `(n * (N - 1) + 0.5) / N` 后经硬件 `coord * N - 0.5` 等价的索引坐标。
        let n_uv = SPANDREL_LUT_UV_DIM as usize;
        let n_r = SPANDREL_LUT_R_DIM as usize;
        let fx = u_n * ((n_uv - 1) as f32);
        let fy = v_n * ((n_uv - 1) as f32);
        let fz = r_n * ((n_r - 1) as f32);

        let x0 = (fx.floor() as usize).min(n_uv - 1);
        let y0 = (fy.floor() as usize).min(n_uv - 1);
        let z0 = (fz.floor() as usize).min(n_r - 1);
        let x1 = (x0 + 1).min(n_uv - 1);
        let y1 = (y0 + 1).min(n_uv - 1);
        let z1 = (z0 + 1).min(n_r - 1);
        let tx = fx - (x0 as f32);
        let ty = fy - (y0 as f32);
        let tz = fz - (z0 as f32);

        let texel = |x: usize, y: usize, z: usize| -> f32 {
            let off = ((z * n_uv + y) * n_uv + x) * 2;
            let bits = u16::from_le_bytes([lut_bytes[off], lut_bytes[off + 1]]);
            f16_bits_to_f32(bits)
        };
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;

        let c000 = texel(x0, y0, z0);
        let c100 = texel(x1, y0, z0);
        let c010 = texel(x0, y1, z0);
        let c110 = texel(x1, y1, z0);
        let c001 = texel(x0, y0, z1);
        let c101 = texel(x1, y0, z1);
        let c011 = texel(x0, y1, z1);
        let c111 = texel(x1, y1, z1);

        let c00 = lerp(c000, c100, tx);
        let c10 = lerp(c010, c110, tx);
        let c01 = lerp(c001, c101, tx);
        let c11 = lerp(c011, c111, tx);
        let c0 = lerp(c00, c10, ty);
        let c1 = lerp(c01, c11, ty);
        lerp(c0, c1, tz)
    }

    /// 精确模拟 `sdf_shadow_blur.wgsl` 的八分象限交换局部 `GL10` 求积。
    fn eval_gl10_f32_wgsl(un: f32, vn: f32, rn: f32, use_sqrt_sub: bool) -> f32 {
        if rn <= 0.0
            || un <= -SPANDREL_REACH_SIGMA
            || un >= rn + SPANDREL_REACH_SIGMA
            || vn <= -SPANDREL_REACH_SIGMA
            || vn >= rn + SPANDREL_REACH_SIGMA
        {
            return 0.0;
        }
        let (su, sv) = if un > vn { (vn, un) } else { (un, vn) };
        let t_lo = (sv - SPANDREL_REACH_SIGMA).max(0.0);
        let t_hi = (sv + SPANDREL_REACH_SIGMA).min(rn);
        if t_hi <= t_lo {
            return 0.0;
        }
        let inv_s2 = std::f32::consts::FRAC_1_SQRT_2;
        let inv_sqrt_2pi = 0.398_942_3_f32;
        let su_s2 = su * inv_s2;

        if use_sqrt_sub {
            let s_lo = t_lo.sqrt();
            let s_hi = t_hi.sqrt();
            let mid = 0.5 * (s_lo + s_hi);
            let half = 0.5 * (s_hi - s_lo);
            let mut acc = 0.0_f32;
            for i in 0..5 {
                let dx = half * GL10_POS_NODES[i];
                let w = GL10_POS_WEIGHTS[i];
                for s in [mid - dx, mid + dx] {
                    let t = s * s;
                    let d = rn - t;
                    let rad = t.max(0.0).sqrt() * (2.0 * rn - t).max(0.0).sqrt();
                    let x_max = (d / (rn + rad).max(1e-6)) * d;
                    let dv = sv - t;
                    let gy = inv_sqrt_2pi * (-0.5 * dv * dv).exp();
                    let ix = gauss_cdf_diff_f32_wgsl(su_s2, (su - x_max) * inv_s2);
                    acc += w * (2.0 * s) * gy * ix;
                }
            }
            return (half * acc).clamp(0.0, 1.0);
        }

        let mid = 0.5 * (t_lo + t_hi);
        let half = 0.5 * (t_hi - t_lo);
        let mut acc = 0.0_f32;
        for i in 0..5 {
            let dx = half * GL10_POS_NODES[i];
            let w = GL10_POS_WEIGHTS[i];
            for t in [mid - dx, mid + dx] {
                let d = rn - t;
                let rad = t.max(0.0).sqrt() * (2.0 * rn - t).max(0.0).sqrt();
                let x_max = (d / (rn + rad).max(1e-6)) * d;
                let dv = sv - t;
                let gy = inv_sqrt_2pi * (-0.5 * dv * dv).exp();
                let ix = gauss_cdf_diff_f32_wgsl(su_s2, (su - x_max) * inv_s2);
                acc += w * gy * ix;
            }
        }
        (half * acc).clamp(0.0, 1.0)
    }

    fn eval_hybrid_spandrel_f32(lut_bytes: &[u8], un: f32, vn: f32, rn: f32) -> f32 {
        if rn <= SPANDREL_LUT_MAX_R {
            sample_lut_trilinear_f32(lut_bytes, un, vn, rn)
        } else {
            eval_gl10_f32_wgsl(un, vn, rn, false)
        }
    }

    #[test]
    fn f16_codec_matches_ieee754_exact_values() {
        assert_eq!(f32_to_f16_bits(0.0), 0x0000);
        assert_eq!(f32_to_f16_bits(1.0), 0x3c00);
        assert_eq!(f32_to_f16_bits(0.5), 0x3800);
        assert_eq!(f32_to_f16_bits(-2.0), 0xc000);
        assert_eq!(f16_bits_to_f32(0x3c00), 1.0);
        assert_eq!(f16_bits_to_f32(0x3800), 0.5);
        assert_eq!(f16_bits_to_f32(0x0001), 5.960_464_5e-8);
        assert_eq!(f32_to_f16_bits(5.960_464_5e-8), 0x0001);
    }

    #[test]
    fn erfc_and_gl10_constants_match_high_precision_reference() {
        let cases = [
            (0.0_f64, 1.0_f64),
            (0.5, 0.479_500_122_186_953_5),
            (1.0, 0.157_299_207_050_285_13),
            (2.0, 0.004_677_734_981_047_266),
            (3.5, 7.430_983_723_638_728e-7),
            (5.0, 1.537_459_794_428_035e-12),
        ];
        for (x, expected) in cases {
            let got = erfc_pos_f64(x);
            let err = (got - expected).abs();
            assert!(
                err <= expected.max(1.0) * 1e-13,
                "erfc_pos_f64({x}) got {got} expected {expected} err {err}"
            );
        }

        let (nodes, weights) = gauss_legendre_nodes_weights(10);
        for i in 0..5 {
            assert!((f64::from(GL10_POS_NODES[i]) - nodes[5 + i]).abs() < 1e-6);
            assert!((f64::from(GL10_POS_WEIGHTS[i]) - weights[5 + i]).abs() < 1e-6);
        }
    }

    #[test]
    fn spandrel_offline_error_table_all_under_0_25_lsb() {
        let lut_bytes = baked_spandrel_lut_bytes();
        assert_eq!(lut_bytes.len(), SPANDREL_LUT_BYTE_LEN);

        // 1. 单角 LUT 域（`r/σ ∈ [0, 4.0]`，专门采样半切片与半纹素最坏插值点）。
        let mut worst_lut_single_lsb = 0.0_f64;
        for &rn in &[0.05_f32, 0.2, 0.5, 1.0, 1.5, 2.0, 2.75, 3.33, 3.93, 4.0] {
            let span = rn + 2.0 * SPANDREL_REACH_SIGMA;
            let samples = 41usize;
            for iu in 0..=samples {
                let un = -SPANDREL_REACH_SIGMA + span * (iu as f32) / (samples as f32);
                for iv in iu..=samples {
                    let vn = -SPANDREL_REACH_SIGMA + span * (iv as f32) / (samples as f32);
                    let got = f64::from(sample_lut_trilinear_f32(lut_bytes, un, vn, rn));
                    let exact =
                        spandrel_phi_reference_f64(f64::from(un), f64::from(vn), f64::from(rn));
                    let lsb = (got - exact).abs() * 255.0;
                    if lsb > worst_lut_single_lsb {
                        worst_lut_single_lsb = lsb;
                    }
                }
            }
        }
        assert!(
            worst_lut_single_lsb < 0.25,
            "Spandrel 96x96x32 3D LUT single-corner worst error {worst_lut_single_lsb:.4} LSB >= 0.25 LSB"
        );

        // 2. 单角 GL10 域（`r/σ ∈ (4.0, 5000.0]`）与纯 GL10 回退域（`r/σ ∈ (0, 4.0]`）。
        let mut worst_gl10_single_lsb = 0.0_f64;
        for &rn in &[4.01_f32, 4.5, 6.0, 10.0, 25.0, 100.0, 500.0, 5000.0] {
            let offsets = [
                -3.0_f32,
                -1.5,
                -0.5,
                0.0,
                0.25,
                0.75,
                1.5,
                3.0,
                rn * 0.15,
                rn * 0.2929,
                rn * 0.5,
                rn * 0.85,
                rn - 1.0,
                rn,
                rn + 1.5,
            ];
            for &un in &offsets {
                for &vn in &offsets {
                    if un < -SPANDREL_REACH_SIGMA
                        || un > rn + SPANDREL_REACH_SIGMA
                        || vn < -SPANDREL_REACH_SIGMA
                        || vn > rn + SPANDREL_REACH_SIGMA
                    {
                        continue;
                    }
                    let got = f64::from(eval_gl10_f32_wgsl(un, vn, rn, false));
                    let exact =
                        spandrel_phi_reference_f64(f64::from(un), f64::from(vn), f64::from(rn));
                    let lsb = (got - exact).abs() * 255.0;
                    if lsb > worst_gl10_single_lsb {
                        worst_gl10_single_lsb = lsb;
                    }
                }
            }
        }
        assert!(
            worst_gl10_single_lsb < 0.25,
            "Spandrel octant-swap GL10 single-corner worst error {worst_gl10_single_lsb:.4} LSB >= 0.25 LSB"
        );

        let mut worst_gl10_fallback_lsb = 0.0_f64;
        for &rn in &[0.05_f32, 0.25, 0.75, 1.5, 2.5, 3.5, 4.0] {
            let span = rn + 2.0 * SPANDREL_REACH_SIGMA;
            for iu in 0..=24 {
                let un = -SPANDREL_REACH_SIGMA + span * (iu as f32) / 24.0;
                for iv in iu..=24 {
                    let vn = -SPANDREL_REACH_SIGMA + span * (iv as f32) / 24.0;
                    let got = f64::from(eval_gl10_f32_wgsl(un, vn, rn, true));
                    let exact =
                        spandrel_phi_reference_f64(f64::from(un), f64::from(vn), f64::from(rn));
                    let lsb = (got - exact).abs() * 255.0;
                    if lsb > worst_gl10_fallback_lsb {
                        worst_gl10_fallback_lsb = lsb;
                    }
                }
            }
        }
        assert!(
            worst_gl10_fallback_lsb < 0.25,
            "Spandrel GL10 sqrt-sub fallback (r/σ <= 4) worst error {worst_gl10_fallback_lsb:.4} LSB >= 0.25 LSB"
        );

        // 3. `r/σ = 4.0` 接缝连续性校验（`LUT(4.0)` vs `GL10(4.0)`）。
        let mut worst_seam_lsb = 0.0_f64;
        let span4 = 4.0_f32 + 2.0 * SPANDREL_REACH_SIGMA;
        for iu in 0..=44 {
            let un = -SPANDREL_REACH_SIGMA + span4 * (iu as f32) / 44.0;
            for iv in iu..=44 {
                let vn = -SPANDREL_REACH_SIGMA + span4 * (iv as f32) / 44.0;
                let lut_val = f64::from(sample_lut_trilinear_f32(lut_bytes, un, vn, 4.0));
                let gl_val = f64::from(eval_gl10_f32_wgsl(un, vn, 4.0, false));
                let jump = (lut_val - gl_val).abs() * 255.0;
                if jump > worst_seam_lsb {
                    worst_seam_lsb = jump;
                }
            }
        }
        assert!(
            worst_seam_lsb < 0.25,
            "Spandrel r/σ=4.0 seam jump {worst_seam_lsb:.4} LSB >= 0.25 LSB"
        );

        // 4. 全 4 角小盒叠加校验（含 2r×2r 紧圆形盒与非对称 4 角盒）。
        let mut worst_4corner_lsb = 0.0_f64;
        let boxes: &[(f32, f32, [f32; 4])] = &[
            (1.0, 1.0, [0.5, 0.5, 0.5, 0.5]),
            (2.0, 2.0, [1.0, 1.0, 1.0, 1.0]),
            (4.0, 4.0, [2.0, 2.0, 2.0, 2.0]),
            (7.5, 7.5, [3.75, 3.75, 3.75, 3.75]),
            (8.0, 8.0, [4.0, 4.0, 4.0, 4.0]),
            (8.2, 8.2, [4.1, 4.1, 4.1, 4.1]),
            (20.0, 12.0, [6.0, 2.5, 4.5, 1.2]),
            (40.0, 40.0, [20.0, 20.0, 20.0, 20.0]),
        ];
        for &(w, h, radii) in boxes {
            for sample_x in 0..=24 {
                let x = -3.0 + (w + 6.0) * (sample_x as f32) / 24.0;
                for sample_y in 0..=24 {
                    let y = -3.0 + (h + 6.0) * (sample_y as f32) / 24.0;
                    let rect_approx = gauss_cdf_diff_f32_wgsl(
                        x * std::f32::consts::FRAC_1_SQRT_2,
                        (x - w) * std::f32::consts::FRAC_1_SQRT_2,
                    ) * gauss_cdf_diff_f32_wgsl(
                        y * std::f32::consts::FRAC_1_SQRT_2,
                        (y - h) * std::f32::consts::FRAC_1_SQRT_2,
                    );
                    let approx = (rect_approx
                        - eval_hybrid_spandrel_f32(lut_bytes, x, y, radii[0])
                        - eval_hybrid_spandrel_f32(lut_bytes, w - x, y, radii[1])
                        - eval_hybrid_spandrel_f32(lut_bytes, w - x, h - y, radii[2])
                        - eval_hybrid_spandrel_f32(lut_bytes, x, h - y, radii[3]))
                    .clamp(0.0, 1.0);

                    let rect_exact = gauss_cdf_diff_f64(
                        f64::from(x) * INV_SQRT_2,
                        f64::from(x - w) * INV_SQRT_2,
                    ) * gauss_cdf_diff_f64(
                        f64::from(y) * INV_SQRT_2,
                        f64::from(y - h) * INV_SQRT_2,
                    );
                    let exact = (rect_exact
                        - spandrel_phi_reference_f64(
                            f64::from(x),
                            f64::from(y),
                            f64::from(radii[0]),
                        )
                        - spandrel_phi_reference_f64(
                            f64::from(w - x),
                            f64::from(y),
                            f64::from(radii[1]),
                        )
                        - spandrel_phi_reference_f64(
                            f64::from(w - x),
                            f64::from(h - y),
                            f64::from(radii[2]),
                        )
                        - spandrel_phi_reference_f64(
                            f64::from(x),
                            f64::from(h - y),
                            f64::from(radii[3]),
                        ))
                    .clamp(0.0, 1.0);

                    let lsb = (f64::from(approx) - exact).abs() * 255.0;
                    if lsb > worst_4corner_lsb {
                        worst_4corner_lsb = lsb;
                    }
                }
            }
        }
        assert!(
            worst_4corner_lsb < 0.25,
            "Spandrel 4-corner small-box worst error {worst_4corner_lsb:.4} LSB >= 0.25 LSB"
        );
    }

    #[cfg(all(windows, feature = "shadow-blur-gl10"))]
    #[test]
    fn gpu_spandrel_lut_and_gl10_fallback_match_within_1_lsb_and_zero_live_resources() {
        use crate::gpu::PlatformBackend;
        use crate::gpu::sdf_pipeline::{
            SdfBatchBuffers, SdfPassTarget, SdfPipelines, ShadowInstance, ShadowKind,
        };
        use zenui_gpu::{
            ClearColor, DeviceRequest, LiveResourceCounts, RenderBackend, TargetOpacityClass,
        };

        let Ok(device) =
            PlatformBackend::default().create_headless_device(&DeviceRequest::default())
        else {
            return;
        };
        let w = 256u32;
        let h = 160u32;
        let fmt = TextureFormat::Rgba8Unorm;
        let mut batches = SdfBatchBuffers::default();

        // 1. LUT 域 (`r/σ = 2.0`)、接缝 (`r/σ = 4.0`)、GL10 域 (`r/σ = 10.0`)、非对称 4 角与 `inset` 内阴影。
        let clip = [0.0, 0.0, w as f32, h as f32];
        let cases = [
            // 小半径 LUT 外阴影 (r=12, sigma=6 -> r/sigma=2.0)
            ShadowInstance {
                kind: ShadowKind::Blur,
                is_inset: false,
                shadow_bounds: [20.0, 20.0, 76.0, 68.0],
                clip_rect: clip,
                cutout_bounds: [20.0, 16.0, 76.0, 64.0],
                cutout_radii: [12.0; 4],
                color: [0.0, 0.0, 0.0, 0.65],
                params: [6.0, 23.0, 0.0, 0.0],
                shadow_radii: [12.0; 4],
                clip_chain: [0; 4],
            },
            // 精确接缝 `r/σ = 4.0` (r=16, sigma=4)
            ShadowInstance {
                kind: ShadowKind::Blur,
                is_inset: false,
                shadow_bounds: [100.0, 20.0, 156.0, 68.0],
                clip_rect: clip,
                cutout_bounds: [100.0, 16.0, 156.0, 64.0],
                cutout_radii: [16.0; 4],
                color: [0.1, 0.2, 0.8, 0.75],
                params: [4.0, 16.0, 0.0, 0.0],
                shadow_radii: [16.0; 4],
                clip_chain: [0; 4],
            },
            // 大半径 `r/σ = 10.0` (r=30, sigma=3 -> GL10 路径) + 非对称四角
            ShadowInstance {
                kind: ShadowKind::Blur,
                is_inset: false,
                shadow_bounds: [180.0, 20.0, 240.0, 72.0],
                clip_rect: clip,
                cutout_bounds: [180.0, 18.0, 240.0, 70.0],
                cutout_radii: [30.0, 6.0, 18.0, 0.0],
                color: [0.8, 0.1, 0.1, 0.7],
                params: [3.0, 13.0, 0.0, 0.0],
                shadow_radii: [30.0, 6.0, 18.0, 0.0],
                clip_chain: [0; 4],
            },
            // 模糊 `inset` 内阴影（四角非对称）
            ShadowInstance {
                kind: ShadowKind::Blur,
                is_inset: true,
                shadow_bounds: [32.0, 96.0, 112.0, 136.0],
                clip_rect: clip,
                cutout_bounds: [24.0, 90.0, 120.0, 144.0],
                cutout_radii: [16.0, 4.0, 12.0, 0.0],
                color: [0.9, 0.0, 0.2, 0.8],
                params: [5.0, 0.0, 1.0, 0.0],
                shadow_radii: [10.0, 2.0, 6.0, 0.0],
                clip_chain: [0; 4],
            },
        ];
        for sh in cases {
            batches.push_shadow_to(SdfPassTarget::Pre, sh);
        }

        let render_mode = |use_lut: bool| -> Vec<u8> {
            let tex = device
                .create_texture(&TextureDescriptor::d2(
                    Some("spandrel parity target"),
                    w,
                    h,
                    fmt,
                    TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
                ))
                .expect("target tex");
            let view = device
                .create_texture_view(tex, &TextureViewDescriptor::default())
                .expect("target view");
            let mut pipes = SdfPipelines::new_with_spandrel_mode(&device, fmt, use_lut);
            pipes.upload_frame((w, h), [255, 255, 255, 255], None, false, &batches);
            let empty_atlas = crate::gpu::sdf_atlas::SdfMaskAtlas::new();
            let empty_images = std::collections::HashMap::new();
            let mut rec = device.create_command_recorder(Some("spandrel parity"));
            pipes.encode_runs(
                &mut rec,
                view,
                TargetOpacityClass::OpaqueScanout,
                Some(ClearColor::from_premul_rgba8([255, 255, 255, 255])),
                &batches.pre_runs,
                &empty_atlas,
                &empty_images,
                None,
                None,
            );
            let cmd = device.finish_recorder(rec);
            device.submit(cmd).expect("submit spandrel");
            let rb = device
                .readback_texture(tex, Extent3d::d2(w, h), fmt)
                .expect("readback");
            drop(pipes);
            device.destroy_texture_view(view);
            device.destroy_texture(tex);
            let mut tight = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    tight.extend_from_slice(&rb.pixel_4(x, y).expect("pixel"));
                }
            }
            tight
        };

        let px_lut = render_mode(true);
        let px_gl10 = render_mode(false);
        assert_eq!(px_lut.len(), px_gl10.len());

        let mut max_diff = 0u8;
        let mut non_white_pixels = 0usize;
        for (a, b) in px_lut
            .as_chunks::<4>()
            .0
            .iter()
            .zip(px_gl10.as_chunks::<4>().0.iter())
        {
            if *a != [255, 255, 255, 255] {
                non_white_pixels += 1;
            }
            for c in 0..4 {
                max_diff = max_diff.max(a[c].abs_diff(b[c]));
            }
        }
        assert!(
            non_white_pixels > 1_000,
            "spandrel parity test must draw substantial visible shadow pixels, got {non_white_pixels}"
        );
        assert!(
            max_diff <= 1,
            "hardware 3D R16Float LUT and pure-GL10 fallback must agree within 1 LSB everywhere, got max_diff={max_diff}"
        );
        assert_eq!(
            device.live_resource_counts(),
            LiveResourceCounts::ZERO,
            "SpandrelLutGpu and SdfPipelines must leave zero live resources on drop"
        );
    }

    #[cfg(all(windows, not(feature = "shadow-blur-gl10")))]
    #[test]
    fn gpu_spandrel_lut_renders_blur_shadows_with_zero_live_resources() {
        use crate::gpu::PlatformBackend;
        use crate::gpu::sdf_pipeline::{
            SdfBatchBuffers, SdfPassTarget, SdfPipelines, ShadowInstance, ShadowKind,
        };
        use zenui_gpu::{
            ClearColor, DeviceRequest, LiveResourceCounts, RenderBackend, TargetOpacityClass,
        };

        let Ok(device) =
            PlatformBackend::default().create_headless_device(&DeviceRequest::default())
        else {
            return;
        };
        let w = 128u32;
        let h = 96u32;
        let fmt = TextureFormat::Rgba8Unorm;
        let mut batches = SdfBatchBuffers::default();
        batches.push_shadow_to(
            SdfPassTarget::Pre,
            ShadowInstance {
                kind: ShadowKind::Blur,
                is_inset: false,
                shadow_bounds: [20.0, 20.0, 88.0, 72.0],
                clip_rect: [0.0, 0.0, w as f32, h as f32],
                cutout_bounds: [20.0, 16.0, 88.0, 68.0],
                cutout_radii: [12.0; 4],
                color: [0.0, 0.0, 0.0, 0.65],
                params: [6.0, 23.0, 0.0, 0.0],
                shadow_radii: [12.0; 4],
                clip_chain: [0; 4],
            },
        );
        let tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("spandrel lut target"),
                w,
                h,
                fmt,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("target tex");
        let view = device
            .create_texture_view(tex, &TextureViewDescriptor::default())
            .expect("target view");
        let mut pipes = SdfPipelines::new(&device, fmt);
        assert!(pipes.use_spandrel_lut(), "Windows D3D12 uses Spandrel LUT");
        pipes.upload_frame((w, h), [255, 255, 255, 255], None, false, &batches);
        let empty_atlas = crate::gpu::sdf_atlas::SdfMaskAtlas::new();
        let empty_images = std::collections::HashMap::new();
        let mut rec = device.create_command_recorder(Some("spandrel lut"));
        pipes.encode_runs(
            &mut rec,
            view,
            TargetOpacityClass::OpaqueScanout,
            Some(ClearColor::from_premul_rgba8([255, 255, 255, 255])),
            &batches.pre_runs,
            &empty_atlas,
            &empty_images,
            None,
            None,
        );
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit spandrel lut");
        let rb = device
            .readback_texture(tex, Extent3d::d2(w, h), fmt)
            .expect("readback");
        let mut non_white = 0usize;
        for y in 0..h {
            for x in 0..w {
                if rb.pixel_4(x, y).expect("pixel") != [255, 255, 255, 255] {
                    non_white += 1;
                }
            }
        }
        assert!(non_white > 100, "expected shadow pixels, got {non_white}");
        drop(pipes);
        device.destroy_texture_view(view);
        device.destroy_texture(tex);
        assert_eq!(
            device.live_resource_counts(),
            LiveResourceCounts::ZERO,
            "SpandrelLutGpu and SdfPipelines must leave zero live resources on drop"
        );
    }
}

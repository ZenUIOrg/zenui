//! 纯安全 Rust IEEE-754 binary16 编解码原语（`#![forbid(unsafe_code)]`）。
//!
//! 供 `SparseStrips` 渐变 FP16 LUT 与阴影 Spandrel 3D LUT 共享，避免基础编码原语
//! 绑定到可选的 `shadows` 特性模块。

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

/// 纯安全 Rust IEEE-754 binary16 解码器（供测试与离线 LUT 三线性误差校验使用）。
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

#[cfg(test)]
mod tests {
    use super::*;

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
}

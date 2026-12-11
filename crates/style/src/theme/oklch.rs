//! oklch 到 sRGB 的确定性转换。
//!
//! shadcn 的主题变量以 oklch 书写，ZenUI 的主题值是 RGBA 字节。本模块按 CSS
//! Color 4 的 OKLab → 线性 sRGB 矩阵转换；超出 sRGB 色域时按色度二分收敛到
//! 色域内再裁剪；按 sRGB 传递函数编码后四舍五入到字节。转换是纯函数：同样
//! 的输入得到同样的字节，不读环境、主题或平台状态。

/// 一个 oklch 颜色。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    /// 感知亮度；0 是黑，1 是白。
    pub lightness: f64,
    /// 色度；0 是无彩色。
    pub chroma: f64,
    /// 色相角，单位是度。
    pub hue: f64,
    /// 不透明度，0–1。
    pub alpha: f64,
}

/// 判定通道在色域内的容差；CSS 的 sRGB 边界按 `[0, 1]` 比较，这里留出浮点余量。
const GAMUT_EPSILON: f64 = 1e-6;

/// 色度二分的迭代次数；固定次数让收敛结果与平台无关。
const GAMUT_ITERATIONS: usize = 16;

impl Oklch {
    /// 不透明的 oklch 颜色。
    pub const fn new(lightness: f64, chroma: f64, hue: f64) -> Self {
        Self {
            lightness,
            chroma,
            hue,
            alpha: 1.0,
        }
    }

    /// 带 alpha 的 oklch 颜色。
    pub const fn with_alpha(lightness: f64, chroma: f64, hue: f64, alpha: f64) -> Self {
        Self {
            lightness,
            chroma,
            hue,
            alpha,
        }
    }

    /// 转换成 sRGB 的 RGBA 字节。
    ///
    /// 步骤是：OKLab → 线性 sRGB；超出 sRGB 色域时保持亮度与色相，把色度
    /// 二分 16 次收敛到色域内；通道裁剪到 `[0, 1]`；按 sRGB 传递函数编码；
    /// 乘以 255 后四舍五入。alpha 同样乘以 255 后四舍五入。
    pub fn to_rgba(self) -> [u8; 4] {
        oklch_to_rgba8(self.lightness, self.chroma, self.hue, self.alpha)
    }
}

/// 将 OKLCH（亮度、色度、色相度、alpha）确定性色域映射并量化为 sRGB RGBA8。
pub(crate) fn oklch_to_rgba8(lightness: f64, chroma: f64, hue: f64, alpha: f64) -> [u8; 4] {
    let (red, green, blue) = linear_srgb(lightness, chroma, hue);
    [
        to_byte(encode_srgb_channel(red)),
        to_byte(encode_srgb_channel(green)),
        to_byte(encode_srgb_channel(blue)),
        to_byte(alpha),
    ]
}

/// 将 OKLab（L, a, b, alpha）确定性色域映射并量化为 sRGB RGBA8（与 [`Oklch::to_rgba`] 共用同一矩阵与色度二分收敛）。
pub(crate) fn oklab_to_rgba8(lightness: f64, a: f64, b: f64, alpha: f64) -> [u8; 4] {
    let direct = oklab_to_linear(lightness, a, b);
    let (red, green, blue) = if in_gamut(direct) {
        clamp(direct)
    } else {
        let chroma = a.hypot(b);
        let hue = b.atan2(a).to_degrees();
        linear_srgb(lightness, chroma, hue)
    };
    [
        to_byte(encode_srgb_channel(red)),
        to_byte(encode_srgb_channel(green)),
        to_byte(encode_srgb_channel(blue)),
        to_byte(alpha),
    ]
}

/// 将线性 sRGB 通道（支持超出 `[0, 1]`）按 sRGB 传递函数编码。
pub(crate) fn encode_srgb_channel(channel: f64) -> f64 {
    let sign = if channel < 0.0 { -1.0 } else { 1.0 };
    let abs = channel.abs();
    sign * if abs <= 0.0031308 {
        12.92 * abs
    } else {
        1.055 * abs.powf(1.0 / 2.4) - 0.055
    }
}

/// 将 sRGB 通道解码为线性 sRGB。
pub(crate) fn decode_srgb_channel(channel: f64) -> f64 {
    let sign = if channel < 0.0 { -1.0 } else { 1.0 };
    let abs = channel.abs();
    sign * if abs <= 0.04045 {
        abs / 12.92
    } else {
        ((abs + 0.055) / 1.055).powf(2.4)
    }
}

/// OKLab 到线性 sRGB（CSS Color 4 矩阵）。
pub(crate) fn oklab_to_linear_srgb(lightness: f64, a: f64, b: f64) -> (f64, f64, f64) {
    oklab_to_linear(lightness, a, b)
}

/// 线性 sRGB 到 OKLab（CSS Color 4 逆矩阵）。
pub(crate) fn linear_srgb_to_oklab(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    (
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    )
}

/// 将 `[0, 1]` 浮点值确定性四舍五入量化为字节。
pub(crate) fn channel_to_byte(value: f64) -> u8 {
    to_byte(value)
}

fn linear_srgb(lightness: f64, chroma: f64, hue: f64) -> (f64, f64, f64) {
    let radians = hue.to_radians();
    let (sin, cos) = (radians.sin(), radians.cos());
    let direct = oklab_to_linear(lightness, chroma * cos, chroma * sin);
    if in_gamut(direct) {
        return clamp(direct);
    }
    let (mut low, mut high) = (0.0, chroma);
    for _ in 0..GAMUT_ITERATIONS {
        let middle = (low + high) / 2.0;
        if in_gamut(oklab_to_linear(lightness, middle * cos, middle * sin)) {
            low = middle;
        } else {
            high = middle;
        }
    }
    clamp(oklab_to_linear(lightness, low * cos, low * sin))
}

fn oklab_to_linear(lightness: f64, a: f64, b: f64) -> (f64, f64, f64) {
    let l = (lightness + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (lightness - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (lightness - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    (
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    )
}

fn in_gamut(channels: (f64, f64, f64)) -> bool {
    let (red, green, blue) = channels;
    [red, green, blue]
        .into_iter()
        .all(|channel| (-GAMUT_EPSILON..=1.0 + GAMUT_EPSILON).contains(&channel))
}

fn clamp(channels: (f64, f64, f64)) -> (f64, f64, f64) {
    let (red, green, blue) = channels;
    (
        red.clamp(0.0, 1.0),
        green.clamp(0.0, 1.0),
        blue.clamp(0.0, 1.0),
    )
}

fn to_byte(value: f64) -> u8 {
    let scaled = (value.clamp(0.0, 1.0) * 255.0 + 0.5).floor();
    u8::try_from(scaled as i64).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::Oklch;

    #[test]
    fn white_and_black_are_exact() {
        assert_eq!(Oklch::new(1.0, 0.0, 0.0).to_rgba(), [255, 255, 255, 255]);
        assert_eq!(Oklch::new(0.0, 0.0, 0.0).to_rgba(), [0, 0, 0, 255]);
    }

    #[test]
    fn neutral_colors_stay_achromatic() {
        let (red, green, blue, alpha) = {
            let [red, green, blue, alpha] = Oklch::new(0.5, 0.0, 137.0).to_rgba();
            (red, green, blue, alpha)
        };
        assert_eq!(red, green);
        assert_eq!(green, blue);
        assert_eq!(alpha, 255);
    }

    #[test]
    fn palette_readings_are_fixed() {
        assert_eq!(
            Oklch::new(0.922, 0.0, 0.0).to_rgba(),
            [229, 229, 229, 255],
            "light border"
        );
        assert_eq!(
            Oklch::new(0.577, 0.245, 27.325).to_rgba(),
            [228, 0, 22, 255],
            "light destructive：超出 sRGB 色域，色度收敛后的读数"
        );
        assert_eq!(
            Oklch::new(0.623, 0.214, 259.815).to_rgba(),
            [50, 128, 255, 255],
            "chart-2"
        );
        assert_eq!(
            Oklch::new(0.704, 0.191, 22.216).to_rgba(),
            [255, 101, 104, 255],
            "dark destructive"
        );
    }

    #[test]
    fn alpha_scales_to_the_nearest_byte() {
        assert_eq!(
            Oklch::with_alpha(1.0, 0.0, 0.0, 0.10).to_rgba(),
            [255, 255, 255, 26]
        );
        assert_eq!(
            Oklch::with_alpha(1.0, 0.0, 0.0, 0.15).to_rgba(),
            [255, 255, 255, 38]
        );
        assert_eq!(Oklch::with_alpha(1.0, 0.0, 0.0, 0.0).to_rgba()[3], 0);
    }

    #[test]
    fn out_of_gamut_colors_come_back_inside_the_gamut() {
        let saturated = Oklch::new(0.7, 0.4, 150.0).to_rgba();
        let repeated = Oklch::new(0.7, 0.4, 150.0).to_rgba();
        assert_eq!(saturated, repeated, "转换没有隐藏状态");
        let [red, green, blue, alpha] = saturated;
        assert!(red < 255 && green < 255 && blue < 255, "{saturated:?}");
        assert_eq!(alpha, 255);
    }
}

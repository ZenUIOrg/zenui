//! 级联与 `ComputedStyle` 使用的定点标量、颜色与环境枚举类型。
//!
//! 本模块不引入浮点字段：所有长度、百分比、倍数、角度、时长与颜色都以紧凑的
//! 定点整数或 RGBA8 字节表示，保证 `ComputedStyle` 与 `Inherited` 满足确定性
//! `Eq + Hash` 契约，浮点值只在布局与绘制引擎边界转换。

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, OnceLock, PoisonError};

use super::property::InternCapacityError;

/// 定点长度的每像素细分单位（1/60 px）。
///
/// 60 同时整除 2、3、4、5、6、10、12、15、20、30 与 60，可无损表达常见小数像素
/// （如 `0.25px`、`0.4px`、`0.5px`、`1.6px`）以及精确的 `1pt = 4/3 px = 80/60 px`；
/// `i32` 量程覆盖 `±35,791,394 px`，可容纳 CSS `calc(infinity * 1px)` 的 33,554,432 px 上限。
pub const APP_UNITS_PER_PX: i32 = 60;

/// CSS `calc(infinity * 1px)` 夹紧后的像素上限（与浏览器 2^25 px 布局单位上限一致）。
pub const MAX_CSS_PX_VALUE: i32 = 33_554_432;

/// 字体族列表驻留表的容量上限，避免动态字体族输入导致无界内存增长。
pub const MAX_INTERNED_FONT_FAMILIES: usize = 4_096;

/// 单条驻留字体族链的最大字节数，避免超长字体列表永久占用全局表内存。
pub const MAX_INTERNED_FONT_FAMILY_BYTES: usize = 1_024;

/// 混合长度/百分比数学表达式驻留表容量上限。
pub const MAX_INTERNED_MATH_LENGTHS: usize = 16_384;

/// 定点像素长度（1/60 px 整数，饱和算术，零浮点）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixedPx(i32);

impl FixedPx {
    /// 零长度 `0px`。
    pub const ZERO: Self = Self(0);
    /// CSS 无限长度夹紧上限（`33,554,432 px`）。
    pub const MAX_CSS: Self = Self(MAX_CSS_PX_VALUE * APP_UNITS_PER_PX);
    /// CSS 负无限长度夹紧下限（`-33,554,432 px`）。
    pub const MIN_CSS: Self = Self(-MAX_CSS_PX_VALUE * APP_UNITS_PER_PX);

    /// 从整数像素构造（饱和夹紧）。
    pub const fn from_px_i32(px: i32) -> Self {
        Self(px.saturating_mul(APP_UNITS_PER_PX))
    }

    /// 从 1/60 px 原始内部单位构造。
    pub const fn from_raw(raw: i32) -> Self {
        Self(raw)
    }

    /// 从有限或无穷 `f64` 像素值确定性四舍五入量化（`NaN` 归零，`±∞` 夹紧到 CSS 极值）。
    pub fn from_f64_px(px: f64) -> Self {
        if px.is_nan() {
            return Self::ZERO;
        }
        if px.is_infinite() {
            return if px.is_sign_positive() {
                Self::MAX_CSS
            } else {
                Self::MIN_CSS
            };
        }
        let scaled = (px * f64::from(APP_UNITS_PER_PX)).round();
        let clamped = scaled.clamp(f64::from(Self::MIN_CSS.0), f64::from(Self::MAX_CSS.0));
        Self(clamped as i32)
    }

    /// 原始 1/60 px 内部整数值。
    pub const fn raw(self) -> i32 {
        self.0
    }

    /// 转为 `f32` 像素值（仅在布局/绘制边界使用）。
    pub fn to_f32_px(self) -> f32 {
        self.0 as f32 / APP_UNITS_PER_PX as f32
    }

    /// 转为 `f64` 像素值（供内部 resolve 运算与诊断格式化）。
    pub fn to_f64_px(self) -> f64 {
        f64::from(self.0) / f64::from(APP_UNITS_PER_PX)
    }

    /// 饱和加法。
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    /// 饱和减法。
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }

    /// 饱和取反。
    pub const fn saturating_neg(self) -> Self {
        Self(self.0.saturating_neg())
    }

    /// 夹紧到非负值（用于 padding、width、border-width 等不允许负值的属性）。
    pub const fn clamp_non_negative(self) -> Self {
        if self.0 < 0 { Self::ZERO } else { self }
    }
}

/// 定点百分比（1/10,000 个百分点；`100%` 存 `1_000_000`，`33.3333%` 存 `333_333`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixedPercent(i32);

impl FixedPercent {
    /// `0%`。
    pub const ZERO: Self = Self(0);
    /// `100%`。
    pub const HUNDRED: Self = Self(1_000_000);
    /// 每 1% 对应的内部缩放基数。
    pub const SCALE: i32 = 10_000;

    /// 从百分数（`50.0` 表示 `50%`）确定性量化。
    pub fn from_f64_percent(pct: f64) -> Self {
        if pct.is_nan() {
            return Self::ZERO;
        }
        let scaled = (pct * f64::from(Self::SCALE)).round();
        let clamped = scaled.clamp(f64::from(i32::MIN + 1), f64::from(i32::MAX));
        Self(clamped as i32)
    }

    /// 内部原始整数值。
    pub const fn raw(self) -> i32 {
        self.0
    }

    /// 转为百分数 `f64`（`50.0` 表示 `50%`）。
    pub fn to_f64_percent(self) -> f64 {
        f64::from(self.0) / f64::from(Self::SCALE)
    }

    /// 转为 `f32` 比率（`50%` 返回 `0.5`）。
    pub fn to_f32_ratio(self) -> f32 {
        (f64::from(self.0) / f64::from(Self::HUNDRED.0)) as f32
    }
}

/// 定点无单位标量倍数（1/1,000,000；`1.0` 存 `1_000_000`，可精确保留 `10/9` 等常见行高比率）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixedFactor(i32);

impl FixedFactor {
    /// `0.0`。
    pub const ZERO: Self = Self(0);
    /// `1.0`。
    pub const ONE: Self = Self(1_000_000);
    /// 内部缩放基数。
    pub const SCALE: i32 = 1_000_000;

    /// 从无单位实数确定性量化。
    pub fn from_f64(value: f64) -> Self {
        if value.is_nan() {
            return Self::ZERO;
        }
        let scaled = (value * f64::from(Self::SCALE)).round();
        let clamped = scaled.clamp(f64::from(i32::MIN + 1), f64::from(i32::MAX));
        Self(clamped as i32)
    }

    /// 从原始百万分之一整数构造。
    pub const fn from_raw(raw: i32) -> Self {
        Self(raw)
    }

    /// 内部原始整数值。
    pub const fn raw(self) -> i32 {
        self.0
    }

    /// 转为 `f64`。
    pub fn to_f64(self) -> f64 {
        f64::from(self.0) / f64::from(Self::SCALE)
    }

    /// 转为 `f32`。
    pub fn to_f32(self) -> f32 {
        self.to_f64() as f32
    }
}

/// 定点角度（1/1,000 度；`180deg` 存 `180_000`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixedDeg(i32);

impl FixedDeg {
    /// `0deg`。
    pub const ZERO: Self = Self(0);
    /// 内部缩放基数。
    pub const SCALE: i32 = 1_000;

    /// 从度数确定性量化。
    pub fn from_f64_deg(deg: f64) -> Self {
        if deg.is_nan() {
            return Self::ZERO;
        }
        let scaled = (deg * f64::from(Self::SCALE)).round();
        let clamped = scaled.clamp(f64::from(i32::MIN + 1), f64::from(i32::MAX));
        Self(clamped as i32)
    }

    /// 转为度数 `f64`。
    pub fn to_f64_deg(self) -> f64 {
        f64::from(self.0) / f64::from(Self::SCALE)
    }
}

/// 定点毫秒时长（`1s` 存 `1_000`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixedMs(i32);

impl FixedMs {
    /// `0ms`。
    pub const ZERO: Self = Self(0);

    /// 从毫秒实数确定性量化。
    pub fn from_f64_ms(ms: f64) -> Self {
        if ms.is_nan() {
            return Self::ZERO;
        }
        let rounded = ms
            .round()
            .clamp(f64::from(i32::MIN + 1), f64::from(i32::MAX));
        Self(rounded as i32)
    }

    /// 整数毫秒值。
    pub const fn millis(self) -> i32 {
        self.0
    }
}

/// 量化后的 sRGB RGBA8 颜色（resolve 阶段落盘形式，全路径 `Copy + Eq + Hash`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ColorRgba(pub [u8; 4]);

impl ColorRgba {
    /// 完全透明黑 `rgba(0, 0, 0, 0)`。
    pub const TRANSPARENT: Self = Self([0, 0, 0, 0]);
    /// 不透明黑 `rgb(0, 0, 0)`。
    pub const BLACK: Self = Self([0, 0, 0, 255]);
    /// 不透明白 `rgb(255, 255, 255)`。
    pub const WHITE: Self = Self([255, 255, 255, 255]);

    /// 构造 RGBA8 颜色。
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self([r, g, b, a])
    }

    /// 转为四字节数组。
    pub const fn to_array(self) -> [u8; 4] {
        self.0
    }

    /// 替换 alpha 通道。
    pub const fn with_alpha(self, alpha: u8) -> Self {
        Self([self.0[0], self.0[1], self.0[2], alpha])
    }

    /// Alpha 字节。
    pub const fn alpha(self) -> u8 {
        self.0[3]
    }
}

/// 驻留后的字体族链句柄（`Copy + Eq + Hash`，保持 `TextStyle: Copy`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontFamilyId(u32);

impl FontFamilyId {
    /// 默认 sans 字体族槽位（固定为 0）。
    pub const DEFAULT_SANS: Self = Self(0);

    /// 驻留一条字体族链字符串；超容量或超出字节上限时返回 [`InternCapacityError`]。
    pub fn try_intern(family: &str) -> Result<Self, InternCapacityError> {
        if family.len() > MAX_INTERNED_FONT_FAMILY_BYTES {
            return Err(InternCapacityError);
        }
        let mut table = font_family_table();
        if let Some(&id) = table.by_name.get(family) {
            return Ok(Self(id));
        }
        if table.names.len() >= MAX_INTERNED_FONT_FAMILIES {
            return Err(InternCapacityError);
        }
        let leaked: &'static str = Box::leak(family.to_owned().into_boxed_str());
        let id = table.names.len() as u32;
        table.names.push(leaked);
        table.by_name.insert(leaked, id);
        Ok(Self(id))
    }

    /// 取回驻留的字体族文本。
    pub fn as_str(self) -> &'static str {
        let table = font_family_table();
        table
            .names
            .get(self.0 as usize)
            .copied()
            .unwrap_or(DEFAULT_FONT_SANS)
    }
}

impl Default for FontFamilyId {
    fn default() -> Self {
        Self::DEFAULT_SANS
    }
}

impl fmt::Debug for FontFamilyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FontFamilyId({:?})", self.as_str())
    }
}

/// 默认无衬线字体回退栈（与 Tailwind / 语料默认 `--font-sans` 一致）。
pub const DEFAULT_FONT_SANS: &str = "-apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, \"Helvetica Neue\", \"Noto Sans\", Arial, sans-serif, \"Apple Color Emoji\", \"Segoe UI Emoji\", \"Segoe UI Symbol\", \"Noto Color Emoji\"";

struct FontFamilyTable {
    by_name: HashMap<&'static str, u32>,
    names: Vec<&'static str>,
}

static FONT_FAMILIES: OnceLock<Mutex<FontFamilyTable>> = OnceLock::new();

fn font_family_table() -> std::sync::MutexGuard<'static, FontFamilyTable> {
    FONT_FAMILIES
        .get_or_init(|| {
            Mutex::new(FontFamilyTable {
                by_name: HashMap::from([(DEFAULT_FONT_SANS, 0)]),
                names: vec![DEFAULT_FONT_SANS],
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// CSS Values 4 `round()` 取整策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RoundStrategy {
    Nearest,
    Up,
    Down,
    ToZero,
}

/// 规范化后的无单位 IEEE-754 双精度标量位表示（用于延迟数学节点，保留 `-0.0`、`±inf` 与全 53 位尾数精度，同时规范化 `NaN` 满足确定性 `Eq + Hash`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MathF64(u64);

impl MathF64 {
    pub(crate) fn from_f64(value: f64) -> Self {
        if value.is_nan() {
            Self(f64::NAN.to_bits())
        } else {
            Self(value.to_bits())
        }
    }

    pub(crate) const fn to_f64(self) -> f64 {
        f64::from_bits(self.0)
    }
}

/// 规范化后的混合长度/百分比数学表达式节点（仅含整数与位编码，满足确定性 `Eq + Hash`）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DeferredMathNode {
    /// 无单位标量数（供 `sign()` / 混合乘除 / `round()` 步长）。
    Number(MathF64),
    /// 绝对像素。
    Px(FixedPx),
    /// 超出 `FixedPx` 范围或非有限（`NaN`/`±infinity`）的高精度像素节点（避免中间量过早钳制或退化）。
    PxExact(MathF64),
    /// 纯百分比。
    Percent(FixedPercent),
    /// 超出 `FixedPercent` 范围的高精度纯百分比（保留如 `3.40282e+38%` 供计算值序列化与继承）。
    PercentExact(MathF64),
    /// 线性组合 `percent + px`。
    Linear { percent: FixedPercent, px: FixedPx },
    /// `min(a, b, ...)`
    Min(Vec<Self>),
    /// `max(a, b, ...)`
    Max(Vec<Self>),
    /// `clamp(lo, pref, hi)`
    Clamp(Box<Self>, Box<Self>, Box<Self>),
    /// 加法。
    Add(Box<Self>, Box<Self>),
    /// 减法。
    Sub(Box<Self>, Box<Self>),
    /// 按无单位标量缩放。
    Scale(Box<Self>, MathF64),
    /// 动态标量乘法（如 `sign(10% - 50px) * -10px`）。
    Mul(Box<Self>, Box<Self>),
    /// 动态除法（同维比值或除以动态标量）。
    Div(Box<Self>, Box<Self>),
    /// `abs(x)`
    Abs(Box<Self>),
    /// `sign(x)`
    Sign(Box<Self>),
    /// `round(strategy, x, step)`
    Round(RoundStrategy, Box<Self>, Box<Self>),
    /// `mod(a, b)`
    Mod(Box<Self>, Box<Self>),
    /// `rem(a, b)`
    Rem(Box<Self>, Box<Self>),
    /// `hypot(a, b, ...)`
    Hypot(Vec<Self>),
    /// `sin(x)`（`is_deg == true` 时入参为角度制，否则为弧度制）。
    Sin { arg: Box<Self>, is_deg: bool },
    /// `cos(x)`（`is_deg == true` 时入参为角度制，否则为弧度制）。
    Cos { arg: Box<Self>, is_deg: bool },
    /// `tan(x)`（`is_deg == true` 时入参为角度制，否则为弧度制）。
    Tan { arg: Box<Self>, is_deg: bool },
    /// `asin(x)`（输出角度制）。
    Asin(Box<Self>),
    /// `acos(x)`（输出角度制）。
    Acos(Box<Self>),
    /// `atan(x)`（输出角度制）。
    Atan(Box<Self>),
    /// `atan2(y, x)`（输出角度制）。
    Atan2(Box<Self>, Box<Self>),
    /// `pow(a, b)`
    Pow(Box<Self>, Box<Self>),
    /// `sqrt(x)`
    Sqrt(Box<Self>),
    /// `exp(x)`
    Exp(Box<Self>),
    /// `log(a)` 或 `log(a, base)`
    Log(Box<Self>, Option<Box<Self>>),
    /// 非负属性使用值期钳制（求值结果 `max(0px, inner)`，保持原始计算值文本序列化）。
    ClampNonNegative(Box<Self>),
}

impl DeferredMathNode {
    pub(crate) fn evaluate_px(&self, percent_basis_px: f64) -> f64 {
        match self {
            Self::Number(n) => n.to_f64(),
            Self::Px(px) => px.to_f64_px(),
            Self::PxExact(px) => px.to_f64(),
            Self::Percent(pct) => percent_basis_px * pct.to_f64_percent() / 100.0,
            Self::PercentExact(pct) => percent_basis_px * pct.to_f64() / 100.0,
            Self::Linear { percent, px } => {
                percent_basis_px * percent.to_f64_percent() / 100.0 + px.to_f64_px()
            }
            Self::Min(items) => items
                .iter()
                .map(|item| item.evaluate_px(percent_basis_px))
                .reduce(super::calc_eval::f64_min_css)
                .unwrap_or(f64::NAN),
            Self::Max(items) => items
                .iter()
                .map(|item| item.evaluate_px(percent_basis_px))
                .reduce(super::calc_eval::f64_max_css)
                .unwrap_or(f64::NAN),
            Self::Clamp(lo, pref, hi) => {
                let l = lo.evaluate_px(percent_basis_px);
                let v = pref.evaluate_px(percent_basis_px);
                let h = hi.evaluate_px(percent_basis_px);
                super::calc_eval::f64_max_css(l, super::calc_eval::f64_min_css(v, h))
            }
            Self::Add(a, b) => a.evaluate_px(percent_basis_px) + b.evaluate_px(percent_basis_px),
            Self::Sub(a, b) => a.evaluate_px(percent_basis_px) - b.evaluate_px(percent_basis_px),
            Self::Scale(inner, s) => inner.evaluate_px(percent_basis_px) * s.to_f64(),
            Self::Mul(a, b) => a.evaluate_px(percent_basis_px) * b.evaluate_px(percent_basis_px),
            Self::Div(a, b) => a.evaluate_px(percent_basis_px) / b.evaluate_px(percent_basis_px),
            Self::Abs(inner) => inner.evaluate_px(percent_basis_px).abs(),
            Self::Sign(inner) => {
                let x = inner.evaluate_px(percent_basis_px);
                if x.is_nan() {
                    f64::NAN
                } else if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    x
                }
            }
            Self::Round(strategy, a, b) => super::calc_eval::css_round(
                *strategy,
                a.evaluate_px(percent_basis_px),
                b.evaluate_px(percent_basis_px),
            ),
            Self::Mod(a, b) => super::calc_eval::css_mod_rem(
                false,
                a.evaluate_px(percent_basis_px),
                b.evaluate_px(percent_basis_px),
            ),
            Self::Rem(a, b) => super::calc_eval::css_mod_rem(
                true,
                a.evaluate_px(percent_basis_px),
                b.evaluate_px(percent_basis_px),
            ),
            Self::Hypot(items) => super::calc_eval::css_hypot(
                items.iter().map(|item| item.evaluate_px(percent_basis_px)),
            ),
            Self::Sin { arg, is_deg } => {
                let x = arg.evaluate_px(percent_basis_px);
                super::calc_eval::css_sin_deg(if *is_deg { x } else { x.to_degrees() })
            }
            Self::Cos { arg, is_deg } => {
                let x = arg.evaluate_px(percent_basis_px);
                super::calc_eval::css_cos_deg(if *is_deg { x } else { x.to_degrees() })
            }
            Self::Tan { arg, is_deg } => {
                let x = arg.evaluate_px(percent_basis_px);
                super::calc_eval::css_tan_deg(if *is_deg { x } else { x.to_degrees() })
            }
            Self::Asin(inner) => inner.evaluate_px(percent_basis_px).asin().to_degrees(),
            Self::Acos(inner) => inner.evaluate_px(percent_basis_px).acos().to_degrees(),
            Self::Atan(inner) => inner.evaluate_px(percent_basis_px).atan().to_degrees(),
            Self::Atan2(y, x) => y
                .evaluate_px(percent_basis_px)
                .atan2(x.evaluate_px(percent_basis_px))
                .to_degrees(),
            Self::Pow(a, b) => super::calc_eval::css_pow(
                a.evaluate_px(percent_basis_px),
                b.evaluate_px(percent_basis_px),
            ),
            Self::Sqrt(inner) => inner.evaluate_px(percent_basis_px).sqrt(),
            Self::Exp(inner) => inner.evaluate_px(percent_basis_px).exp(),
            Self::Log(a, base) => super::calc_eval::css_log(
                a.evaluate_px(percent_basis_px),
                base.as_ref().map(|b| b.evaluate_px(percent_basis_px)),
            ),
            Self::ClampNonNegative(inner) => {
                let v = inner.evaluate_px(percent_basis_px);
                if v.is_nan() || v < 0.0 { 0.0 } else { v }
            }
        }
    }

    pub(crate) fn to_css_string(&self) -> String {
        match self {
            Self::Number(n) => super::calc_eval::format_calc_number(n.to_f64()),
            Self::Px(px) => super::calc_eval::format_css_px(px.to_f64_px()),
            Self::PxExact(px) => {
                let v = px.to_f64();
                if v.is_finite() {
                    format!("{}px", super::calc_eval::format_css_number(v))
                } else {
                    format!("calc({} * 1px)", super::calc_eval::format_calc_number(v))
                }
            }
            Self::Percent(pct) => {
                format!(
                    "{}%",
                    super::calc_eval::format_css_number(pct.to_f64_percent())
                )
            }
            Self::PercentExact(pct) => {
                let v = pct.to_f64();
                if v.is_finite() {
                    format!("{}%", super::calc_eval::format_css_number(v))
                } else {
                    format!("calc({} * 1%)", super::calc_eval::format_calc_number(v))
                }
            }
            Self::Linear { percent, px } => {
                super::calc_eval::format_length_percentage(LengthPercentage::Calc {
                    percent: *percent,
                    px: *px,
                })
            }
            Self::Min(items) => {
                let parts: Vec<String> = items.iter().map(Self::to_css_string).collect();
                format!("min({})", parts.join(", "))
            }
            Self::Max(items) => {
                let parts: Vec<String> = items.iter().map(Self::to_css_string).collect();
                format!("max({})", parts.join(", "))
            }
            Self::Clamp(lo, pref, hi) => format!(
                "clamp({}, {}, {})",
                lo.to_css_string(),
                pref.to_css_string(),
                hi.to_css_string()
            ),
            Self::Add(a, b) => format!("calc({} + {})", a.to_css_string(), b.to_css_string()),
            Self::Sub(a, b) => format!("calc({} - {})", a.to_css_string(), b.to_css_string()),
            Self::Scale(inner, s) => format!(
                "calc({} * {})",
                inner.to_css_string(),
                super::calc_eval::format_calc_number(s.to_f64())
            ),
            Self::Mul(a, b) => format!("calc({} * {})", a.to_css_string(), b.to_css_string()),
            Self::Div(a, b) => format!("calc({} / {})", a.to_css_string(), b.to_css_string()),
            Self::Abs(inner) => format!("abs({})", inner.to_css_string()),
            Self::Sign(inner) => format!("sign({})", inner.to_css_string()),
            Self::Round(strategy, a, b) => {
                let kw = match strategy {
                    RoundStrategy::Nearest => "",
                    RoundStrategy::Up => "up, ",
                    RoundStrategy::Down => "down, ",
                    RoundStrategy::ToZero => "to-zero, ",
                };
                format!("round({kw}{}, {})", a.to_css_string(), b.to_css_string())
            }
            Self::Mod(a, b) => format!("mod({}, {})", a.to_css_string(), b.to_css_string()),
            Self::Rem(a, b) => format!("rem({}, {})", a.to_css_string(), b.to_css_string()),
            Self::Hypot(items) => {
                let parts: Vec<String> = items.iter().map(Self::to_css_string).collect();
                format!("hypot({})", parts.join(", "))
            }
            Self::Sin { arg, is_deg } => {
                if *is_deg {
                    format!("sin(calc({} * 1deg))", arg.to_css_string())
                } else {
                    format!("sin({})", arg.to_css_string())
                }
            }
            Self::Cos { arg, is_deg } => {
                if *is_deg {
                    format!("cos(calc({} * 1deg))", arg.to_css_string())
                } else {
                    format!("cos({})", arg.to_css_string())
                }
            }
            Self::Tan { arg, is_deg } => {
                if *is_deg {
                    format!("tan(calc({} * 1deg))", arg.to_css_string())
                } else {
                    format!("tan({})", arg.to_css_string())
                }
            }
            Self::Asin(inner) => format!("calc(asin({}) / 1deg)", inner.to_css_string()),
            Self::Acos(inner) => format!("calc(acos({}) / 1deg)", inner.to_css_string()),
            Self::Atan(inner) => format!("calc(atan({}) / 1deg)", inner.to_css_string()),
            Self::Atan2(y, x) => {
                format!(
                    "calc(atan2({}, {}) / 1deg)",
                    y.to_css_string(),
                    x.to_css_string()
                )
            }
            Self::Pow(a, b) => format!("pow({}, {})", a.to_css_string(), b.to_css_string()),
            Self::Sqrt(inner) => format!("sqrt({})", inner.to_css_string()),
            Self::Exp(inner) => format!("exp({})", inner.to_css_string()),
            Self::Log(a, Some(b)) => format!("log({}, {})", a.to_css_string(), b.to_css_string()),
            Self::Log(a, None) => format!("log({})", a.to_css_string()),
            Self::ClampNonNegative(inner) => inner.to_css_string(),
        }
    }
}

/// 驻留后的混合长度/百分比数学表达式句柄（`Copy + Eq + Hash`，用于 `min()`/`max()`/`clamp()`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MathLengthId(u32);

struct MathLengthTable {
    by_node: HashMap<DeferredMathNode, u32>,
    nodes: Vec<DeferredMathNode>,
}

static MATH_LENGTHS: OnceLock<Mutex<MathLengthTable>> = OnceLock::new();

fn math_length_table() -> std::sync::MutexGuard<'static, MathLengthTable> {
    MATH_LENGTHS
        .get_or_init(|| {
            Mutex::new(MathLengthTable {
                by_node: HashMap::new(),
                nodes: Vec::new(),
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

impl MathLengthId {
    pub(crate) fn try_intern(node: DeferredMathNode) -> Option<Self> {
        let mut table = math_length_table();
        if let Some(&id) = table.by_node.get(&node) {
            return Some(Self(id));
        }
        if table.nodes.len() >= MAX_INTERNED_MATH_LENGTHS {
            return None;
        }
        let id = table.nodes.len() as u32;
        table.nodes.push(node.clone());
        table.by_node.insert(node, id);
        Some(Self(id))
    }

    /// 按给定的百分比参照基数（像素）求值该数学表达式（按 CSS Values 4 将非有限结果钳制至有限像素范围）。
    pub fn resolve_px(self, percent_basis_px: f32) -> f32 {
        let table = math_length_table();
        table.nodes.get(self.0 as usize).map_or(0.0, |n| {
            let raw = n.evaluate_px(f64::from(percent_basis_px));
            if raw.is_nan() {
                0.0
            } else {
                let max = f64::from(MAX_CSS_PX_VALUE);
                raw.clamp(-max, max) as f32
            }
        })
    }

    pub(crate) fn clone_node(self) -> Option<DeferredMathNode> {
        let table = math_length_table();
        table.nodes.get(self.0 as usize).cloned()
    }

    /// 格式化为标准 CSS `min(...)` / `max(...)` / `clamp(...)` 串。
    pub fn to_css_string(self) -> String {
        let table = math_length_table();
        table
            .nodes
            .get(self.0 as usize)
            .map_or_else(|| "0px".to_owned(), DeferredMathNode::to_css_string)
    }
}

impl fmt::Debug for MathLengthId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MathLengthId({:?})", self.to_css_string())
    }
}

/// 定点长度、百分比、线性混合 `calc(p% + l px)` 或非线性混合数学表达式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LengthPercentage {
    /// 绝对定点像素长度。
    Px(FixedPx),
    /// 定点百分比。
    Percent(FixedPercent),
    /// 无法在 resolve 期消去百分比的线性组合 `percent + px`。
    Calc {
        /// 百分比分量。
        percent: FixedPercent,
        /// 绝对像素分量。
        px: FixedPx,
    },
    /// 混合 `%` 与 `px` 的非线性数学表达式（如 `min(100%, 600px)`、`clamp(10px, 50%, 100px)`）。
    Math(MathLengthId),
}

impl LengthPercentage {
    /// 按给定百分比基数（像素）求值为 `f32` 像素值。
    pub fn resolve_px(self, percent_basis_px: f32) -> f32 {
        match self {
            Self::Px(px) => px.to_f32_px(),
            Self::Percent(pct) => percent_basis_px * pct.to_f32_ratio(),
            Self::Calc { percent, px } => {
                percent_basis_px * percent.to_f32_ratio() + px.to_f32_px()
            }
            Self::Math(id) => id.resolve_px(percent_basis_px),
        }
    }
}

impl Default for LengthPercentage {
    fn default() -> Self {
        Self::Px(FixedPx::ZERO)
    }
}

/// 可取 `auto` 的定点长度/百分比。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LengthPercentageOrAuto {
    /// `auto`
    #[default]
    Auto,
    /// 具体长度或百分比。
    Value(LengthPercentage),
}

/// 盒尺寸取值（支持 `auto`、固有尺寸关键字、`none` 与长度/百分比）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SizeValue {
    /// `auto`
    #[default]
    Auto,
    /// `none`（仅 `max-width` / `max-height`）
    None,
    /// `min-content`
    MinContent,
    /// `max-content`
    MaxContent,
    /// `fit-content`
    FitContent,
    /// 定点长度、百分比或线性 `calc()`。
    Length(LengthPercentage),
}

/// 盒间距值（`row-gap` / `column-gap`，CSS Box Alignment 初始值为 `normal`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GapVal {
    /// CSS 初始值 `normal`（在 flex/grid 布局期解析为 `0px`）。
    #[default]
    Normal,
    /// 显式长度或百分比。
    Length(LengthPercentage),
}

impl GapVal {
    /// 转为布局期使用的 [`LengthPercentage`]（`Normal` 映射为 `0px`）。
    #[must_use]
    pub const fn to_length_percentage(self) -> LengthPercentage {
        match self {
            Self::Normal => LengthPercentage::Px(FixedPx::ZERO),
            Self::Length(lp) => lp,
        }
    }
}

/// 四边盒模型值（上、右、下、左）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BoxEdges<T> {
    /// 上边。
    pub top: T,
    /// 右边。
    pub right: T,
    /// 下边。
    pub bottom: T,
    /// 左边。
    pub left: T,
}

impl<T: Copy> BoxEdges<T> {
    /// 四边统一取值。
    pub const fn all(value: T) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }
}

/// 四角圆角半径。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BorderRadii {
    /// 左上角。
    pub top_left: LengthPercentage,
    /// 右上角。
    pub top_right: LengthPercentage,
    /// 右下角。
    pub bottom_right: LengthPercentage,
    /// 左下角。
    pub bottom_left: LengthPercentage,
}

/// 书写方向（供逻辑属性映射与 `:dir(...)` 匹配）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CascadeDirection {
    /// 从左到右。
    #[default]
    Ltr,
    /// 从右到左。
    Rtl,
}

/// 媒体类型（供 `@media` 求值）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CascadeMediaType {
    /// 屏幕介质。
    #[default]
    Screen,
    /// 打印介质。
    Print,
}

/// 伪元素目标（Tier 1 公共面枚举，不暴露内部解析器类型）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CascadePseudoElement {
    /// `::before`
    Before,
    /// `::after`
    After,
    /// `::placeholder`
    Placeholder,
    /// `::selection`
    Selection,
}

/// 系统配色方案偏好（`prefers-color-scheme`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorSchemePref {
    /// 浅色。
    #[default]
    Light,
    /// 深色。
    Dark,
}

/// 减少动效偏好（`prefers-reduced-motion`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReducedMotionPref {
    /// 无偏好。
    #[default]
    NoPreference,
    /// 减少动效。
    Reduce,
}

/// 对比度偏好（`prefers-contrast`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContrastPref {
    /// 无偏好。
    #[default]
    NoPreference,
    /// 高对比度。
    More,
    /// 低对比度。
    Less,
    /// 自定义对比度。
    Custom,
}

/// 强制配色模式（`forced-colors`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ForcedColorsPref {
    /// 未启用强制配色。
    #[default]
    None,
    /// 启用强制配色（高对比度系统色覆盖）。
    Active,
}

/// 指针精度（`pointer` / `any-pointer`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerPref {
    /// 无指针设备。
    None,
    /// 粗精度指针（触控）。
    Coarse,
    /// 精细指针（鼠标/触控板）。
    #[default]
    Fine,
}

/// 悬停能力（`hover` / `any-hover`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HoverPref {
    /// 不支持悬停。
    None,
    /// 支持悬停。
    #[default]
    Hover,
}

/// `forced-color-adjust` 属性的计算值（CSS Color Adjust Level 1）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ForcedColorAdjust {
    /// 自动强制应用系统色。
    #[default]
    Auto,
    /// 跳过强制配色覆盖，保留作者颜色。
    None,
    /// 继承父级 `color`（仍允许其它属性受强制配色调整）。
    PreserveParentColor,
}

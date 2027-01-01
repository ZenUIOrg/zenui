//! 级联与 `ComputedStyle` 使用的定点标量、颜色与环境枚举类型。
//!
//! 本模块不引入浮点字段：所有长度、百分比、倍数、角度、时长与颜色都以紧凑的
//! 定点整数或 RGBA8 字节表示，保证 `ComputedStyle` 与 `Inherited` 满足确定性
//! `Eq + Hash` 契约，浮点值只在布局与绘制引擎边界转换。

use std::collections::HashMap;
use std::fmt;
use std::sync::{OnceLock, PoisonError, RwLock};

use super::slab::ChunkedSlab;

pub(crate) use super::deferred_math::{DeferredMathNode, MathF64};
pub use super::deferred_math::{MAX_INTERNED_MATH_LENGTHS, MathLengthId};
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

    /// 从原始万分之一百分点整数构造。
    pub const fn from_raw(raw: i32) -> Self {
        Self(raw)
    }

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

    /// 内部原始千分之一度整数值。
    pub const fn raw(self) -> i32 {
        self.0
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

/// CSS 通用字体族关键字（与 Parley `GenericFamily` 对齐）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GenericFontFamily {
    /// `serif`
    Serif,
    /// `sans-serif`
    SansSerif,
    /// `monospace`
    Monospace,
    /// `cursive`
    Cursive,
    /// `fantasy`
    Fantasy,
    /// `system-ui`（含 `-apple-system` / `BlinkMacSystemFont` 别名）
    SystemUi,
    /// `ui-serif`
    UiSerif,
    /// `ui-sans-serif`
    UiSansSerif,
    /// `ui-monospace`
    UiMonospace,
    /// `ui-rounded`
    UiRounded,
    /// `emoji`
    Emoji,
    /// `math`
    Math,
    /// `fangsong`
    FangSong,
}

impl GenericFontFamily {
    /// 解析未加引号的 CSS 通用字体族关键字（ASCII 大小写无关）。
    pub fn from_css_keyword(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("serif") {
            Some(Self::Serif)
        } else if name.eq_ignore_ascii_case("sans-serif") {
            Some(Self::SansSerif)
        } else if name.eq_ignore_ascii_case("monospace") {
            Some(Self::Monospace)
        } else if name.eq_ignore_ascii_case("cursive") {
            Some(Self::Cursive)
        } else if name.eq_ignore_ascii_case("fantasy") {
            Some(Self::Fantasy)
        } else if name.eq_ignore_ascii_case("system-ui")
            || name.eq_ignore_ascii_case("-apple-system")
            || name.eq_ignore_ascii_case("blinkmacsystemfont")
        {
            Some(Self::SystemUi)
        } else if name.eq_ignore_ascii_case("ui-serif") {
            Some(Self::UiSerif)
        } else if name.eq_ignore_ascii_case("ui-sans-serif") {
            Some(Self::UiSansSerif)
        } else if name.eq_ignore_ascii_case("ui-monospace") {
            Some(Self::UiMonospace)
        } else if name.eq_ignore_ascii_case("ui-rounded") {
            Some(Self::UiRounded)
        } else if name.eq_ignore_ascii_case("emoji") {
            Some(Self::Emoji)
        } else if name.eq_ignore_ascii_case("math") {
            Some(Self::Math)
        } else if name.eq_ignore_ascii_case("fangsong") {
            Some(Self::FangSong)
        } else {
            None
        }
    }
}

/// 驻留字体族回退链中的单项（具名家族或通用关键字）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontFamilyItem {
    /// 具名字体族（已解引号与转义）。
    Named(&'static str),
    /// CSS 通用字体族关键字。
    Generic(GenericFontFamily),
}

/// 内部构造阶段拥有的字体族项（驻留写入表时转为 `'static`）。
pub(crate) enum OwnedFontFamilyItem {
    Named(String),
    Generic(GenericFontFamily),
}

/// 驻留后的字体族链句柄（`Copy + Eq + Hash`，保持 `TextStyle: Copy`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontFamilyId(u32);

impl FontFamilyId {
    /// 默认 sans 字体族槽位（固定为 0）。
    pub const DEFAULT_SANS: Self = Self(0);

    /// 驻留一条字体族链字符串；超容量或超出字节上限时返回 [`InternCapacityError`]。
    pub fn try_intern(family: &str) -> Result<Self, InternCapacityError> {
        if family == DEFAULT_FONT_SANS {
            return Ok(Self::DEFAULT_SANS);
        }
        Self::try_intern_entries(family, parse_font_family_items_fallback(family))
    }

    /// 以结构化 AST 项驻留一条已格式化字体族链（按键名 + 结构化项种类区分具名与通用关键字，避免冲突）。
    pub(crate) fn try_intern_entries(
        family: &str,
        items: Vec<OwnedFontFamilyItem>,
    ) -> Result<Self, InternCapacityError> {
        if family.len() > MAX_INTERNED_FONT_FAMILY_BYTES {
            return Err(InternCapacityError);
        }
        {
            let table = font_family_read();
            if let Some(bucket) = table.by_name.get(family) {
                for &id in bucket {
                    let stored = if id == 0 {
                        DEFAULT_FONT_SANS_ITEMS
                    } else {
                        FONT_FAMILY_SLAB
                            .get(id as usize)
                            .map_or(DEFAULT_FONT_SANS_ITEMS, |e| e.1)
                    };
                    if font_family_items_match(stored, &items) {
                        return Ok(Self(id));
                    }
                }
            }
            if table.len >= MAX_INTERNED_FONT_FAMILIES {
                return Err(InternCapacityError);
            }
        }
        let mut table = font_family_write();
        if let Some(bucket) = table.by_name.get(family) {
            for &id in bucket {
                let stored = if id == 0 {
                    DEFAULT_FONT_SANS_ITEMS
                } else {
                    FONT_FAMILY_SLAB
                        .get(id as usize)
                        .map_or(DEFAULT_FONT_SANS_ITEMS, |e| e.1)
                };
                if font_family_items_match(stored, &items) {
                    return Ok(Self(id));
                }
            }
        }
        if table.len >= MAX_INTERNED_FONT_FAMILIES {
            return Err(InternCapacityError);
        }
        let existing_key: Option<&'static str> = table.by_name.get(family).and_then(|bucket| {
            bucket.first().map(|&id| {
                if id == 0 {
                    DEFAULT_FONT_SANS
                } else {
                    FONT_FAMILY_SLAB
                        .get(id as usize)
                        .map_or(DEFAULT_FONT_SANS, |e| e.0)
                }
            })
        });
        let leaked: &'static str =
            existing_key.unwrap_or_else(|| Box::leak(family.to_owned().into_boxed_str()));
        let parsed: Vec<FontFamilyItem> = items
            .into_iter()
            .map(|item| match item {
                OwnedFontFamilyItem::Named(name) => {
                    FontFamilyItem::Named(Box::leak(name.into_boxed_str()))
                }
                OwnedFontFamilyItem::Generic(g) => FontFamilyItem::Generic(g),
            })
            .collect();
        let leaked_items: &'static [FontFamilyItem] = Box::leak(parsed.into_boxed_slice());
        let id = table.len as u32;
        FONT_FAMILY_SLAB.set(id as usize, (leaked, leaked_items));
        table.len += 1;
        table.by_name.entry(leaked).or_default().push(id);
        Ok(Self(id))
    }

    /// 取回驻留的字体族文本（读路径完全无锁）。
    #[inline]
    pub fn as_str(self) -> &'static str {
        if self.0 == 0 {
            return DEFAULT_FONT_SANS;
        }
        FONT_FAMILY_SLAB
            .get(self.0 as usize)
            .map_or(DEFAULT_FONT_SANS, |e| e.0)
    }

    /// 取回驻留的结构化字体族回退链（供渲染器零解析、无锁直接映射到 Parley）。
    #[inline]
    pub fn families(self) -> &'static [FontFamilyItem] {
        if self.0 == 0 {
            return DEFAULT_FONT_SANS_ITEMS;
        }
        FONT_FAMILY_SLAB
            .get(self.0 as usize)
            .map_or(DEFAULT_FONT_SANS_ITEMS, |e| e.1)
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

const DEFAULT_FONT_SANS_ITEMS: &[FontFamilyItem] = &[
    FontFamilyItem::Generic(GenericFontFamily::SystemUi),
    FontFamilyItem::Generic(GenericFontFamily::SystemUi),
    FontFamilyItem::Named("Segoe UI"),
    FontFamilyItem::Named("Roboto"),
    FontFamilyItem::Named("Helvetica Neue"),
    FontFamilyItem::Named("Noto Sans"),
    FontFamilyItem::Named("Arial"),
    FontFamilyItem::Generic(GenericFontFamily::SansSerif),
    FontFamilyItem::Named("Apple Color Emoji"),
    FontFamilyItem::Named("Segoe UI Emoji"),
    FontFamilyItem::Named("Segoe UI Symbol"),
    FontFamilyItem::Named("Noto Color Emoji"),
];

fn parse_font_family_items_fallback(raw: &str) -> Vec<OwnedFontFamilyItem> {
    #[cfg(feature = "runtime-css")]
    {
        let Ok(val) = zenui_css_value_parse::value::parse_value(raw) else {
            return Vec::new();
        };
        let items = match &val {
            zenui_css_ir::value::CssValue::List {
                separator: zenui_css_ir::value::ListSeparator::Comma,
                items,
            } => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let name = super::resolve_apply_fx::extract_font_family_name(item);
            if name.is_empty() {
                continue;
            }
            let is_quoted = matches!(item, zenui_css_ir::value::CssValue::String(_));
            if !is_quoted && let Some(generic) = GenericFontFamily::from_css_keyword(&name) {
                out.push(OwnedFontFamilyItem::Generic(generic));
            } else {
                out.push(OwnedFontFamilyItem::Named(name));
            }
        }
        out
    }
    #[cfg(not(feature = "runtime-css"))]
    {
        super::static_value_parse::parse_static_font_family_items(raw)
            .into_iter()
            .map(|(name, is_quoted)| {
                if !is_quoted && let Some(generic) = GenericFontFamily::from_css_keyword(&name) {
                    OwnedFontFamilyItem::Generic(generic)
                } else {
                    OwnedFontFamilyItem::Named(name)
                }
            })
            .collect()
    }
}

fn font_family_items_match(stored: &[FontFamilyItem], cand: &[OwnedFontFamilyItem]) -> bool {
    stored.len() == cand.len()
        && stored.iter().zip(cand.iter()).all(|(a, b)| match (a, b) {
            (FontFamilyItem::Named(na), OwnedFontFamilyItem::Named(nb)) => *na == nb.as_str(),
            (FontFamilyItem::Generic(ga), OwnedFontFamilyItem::Generic(gb)) => ga == gb,
            _ => false,
        })
}

struct FontFamilyTable {
    by_name: HashMap<&'static str, Vec<u32>>,
    len: usize,
}

const _: () = assert!(128 * 32 == MAX_INTERNED_FONT_FAMILIES);
static FONT_FAMILY_SLAB: ChunkedSlab<(&'static str, &'static [FontFamilyItem]), 128, 32> =
    ChunkedSlab::new();
static FONT_FAMILIES: OnceLock<RwLock<FontFamilyTable>> = OnceLock::new();

fn font_family_lock() -> &'static RwLock<FontFamilyTable> {
    FONT_FAMILIES.get_or_init(|| {
        RwLock::new(FontFamilyTable {
            by_name: HashMap::from([(DEFAULT_FONT_SANS, vec![0])]),
            len: 1,
        })
    })
}

fn font_family_read() -> std::sync::RwLockReadGuard<'static, FontFamilyTable> {
    font_family_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

fn font_family_write() -> std::sync::RwLockWriteGuard<'static, FontFamilyTable> {
    font_family_lock()
        .write()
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

    /// 按给定百分比基数（像素）以全 `f64` 精度求值为像素值，避免 `2^25 px` 量级色标/圆心/背景定位经 `f32` 截断。
    pub fn resolve_px_f64(self, percent_basis_px: f64) -> f64 {
        match self {
            Self::Px(px) => px.to_f64_px(),
            Self::Percent(pct) => percent_basis_px * (pct.to_f64_percent() / 100.0),
            Self::Calc { percent, px } => {
                percent_basis_px * (percent.to_f64_percent() / 100.0) + px.to_f64_px()
            }
            Self::Math(id) => id.resolve_px_f64(percent_basis_px),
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
    /// `content`（仅 `flex-basis`）
    Content,
    /// `none`（仅 `max-width` / `max-height`）
    None,
    /// `min-content`
    MinContent,
    /// `max-content`
    MaxContent,
    /// `fit-content`
    FitContent,
    /// `stretch`
    Stretch,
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

/// 样式表或样式集涉及的伪元素 4 位掩码（用于 O(1) 跳过无伪元素规则的节点）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PseudoElementMask(u8);

impl PseudoElementMask {
    /// 不含任何伪元素规则。
    pub const NONE: Self = Self(0);
    /// 包含 `::before` 规则。
    pub const BEFORE: Self = Self(1 << 0);
    /// 包含 `::after` 规则。
    pub const AFTER: Self = Self(1 << 1);
    /// 包含 `::placeholder` 规则。
    pub const PLACEHOLDER: Self = Self(1 << 2);
    /// 包含 `::selection` 规则。
    pub const SELECTION: Self = Self(1 << 3);
    /// 包含全部 4 个 ZenUI 伪元素位。
    pub const ALL: Self = Self(0b1111);

    /// 将单个 [`CascadePseudoElement`] 转换为对应位。
    #[must_use]
    pub const fn from_pseudo(pe: CascadePseudoElement) -> Self {
        match pe {
            CascadePseudoElement::Before => Self::BEFORE,
            CascadePseudoElement::After => Self::AFTER,
            CascadePseudoElement::Placeholder => Self::PLACEHOLDER,
            CascadePseudoElement::Selection => Self::SELECTION,
        }
    }

    /// 按位合并两个掩码。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 是否包含指定位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0 && other.0 != 0
    }

    /// 是否为空掩码。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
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

/// `text-decoration-thickness` 的计算值（区分 `auto`、`from-font` 与显式长度/百分比）。
///
/// 利用 [`LengthPercentage`] 判别式 niche，体积与 [`LengthPercentageOrAuto`] 完全相等（12 字节）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextDecorationThicknessVal {
    /// 由渲染器按字号启发式决定粗细。
    #[default]
    Auto,
    /// 使用字体度量表中的下划线粗细（字体缺失有效度量时回落至 `Auto`）。
    FromFont,
    /// 显式长度或相对字号的百分比。
    Value(LengthPercentage),
}

impl TextDecorationThicknessVal {
    /// 将 [`LengthPercentageOrAuto`] 转为 [`TextDecorationThicknessVal`]。
    #[must_use]
    pub const fn from_lp_or_auto(v: LengthPercentageOrAuto) -> Self {
        match v {
            LengthPercentageOrAuto::Auto => Self::Auto,
            LengthPercentageOrAuto::Value(lp) => Self::Value(lp),
        }
    }
}

const _: () = assert!(
    std::mem::size_of::<TextDecorationThicknessVal>()
        == std::mem::size_of::<LengthPercentageOrAuto>()
);

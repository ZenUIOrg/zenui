//! Parley 文本整形、S08 排版预处理、统一最优断行与 caret/selection 几何。
//!
//! 子模块职责划分：
//! - [`transform`]：CSS Text 3/4 空白折叠、大小写/假名变换、合成小型大写、`SourceMap` 双向映射；
//! - [`opentype`]：OpenType 特性/变体轴合并与 `skrifa` GSUB 原生小型大写探测；
//! - [`hyphen`]：公开 [`HyphenationProvider`] trait、内置纯 Rust 英文 Liang 引擎与行尾连字符注入；
//! - [`line_break`]：零重整形机会图提取、统一有界 Knuth-Plass DP（`balance`/`pretty`/`stable`）与无损提交；
//! - [`color`]：COLR / 位图彩色字形格式分类。

mod color;
mod hyphen;
mod line_break;
mod opentype;
mod shaped;
mod system_fonts;
mod transform;

#[cfg(test)]
mod s08_tests;
#[cfg(test)]
mod tests;

#[cfg(feature = "gpu")]
pub(crate) use color::ColorGlyphCapabilities;
pub use color::ColorGlyphFormat;
pub(crate) use color::classify as classify_color_glyphs;
pub use hyphen::HyphenationProvider;
pub(crate) use shaped::{ShapedText, line_geometry, runs, runs_arc};
pub(crate) use system_fonts::{DynamicSystemFontState, parley_font_families};
pub use system_fonts::{
    SystemFontFamilyFiles, SystemFontFileRef, SystemFontProvider, SystemGenericFamily,
};

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::sync::Arc;

use parley::layout::{BreakReason, ContentWidths, PositionedLayoutItem};
use parley::{
    Alignment, BaseDirection, DictionaryProvider, FontContext, FontData, FontFamily,
    FontFamilyName, FontFeatures, FontVariations, InlineBox, InlineBoxKind, Layout, LayoutContext,
    OverflowWrap as ParleyOverflowWrap, StyleProperty, TextWrapMode as ParleyWrapMode,
    VerticalAlign, WhiteSpaceCollapse as ParleyWhiteSpaceCollapse, WordBreak as ParleyWordBreak,
};
use taffy::prelude::{AvailableSpace, Size as TaffySize};

use zenui_style::cascade::{
    FixedPercent, FixedPx, FontFamilyId, FontFeatureSettingsId, FontSmoothingVal, FontStyleVal,
    FontVariantCapsVal, FontVariantNumericFlags, FontVariationSettingsId, HyphensVal,
    LengthPercentage, SpacingVal, TabSizeVal, TextAlignVal, TextIndentFlags, TextOverflowVal,
    TextTransformVal, TextWrapStyleVal, WhiteSpaceCollapseVal,
};
use zenui_style::{
    Direction, LetterSpacing as StyleLetterSpacing, OverflowWrap, TextDecoration, TextWrapMode,
    WordBreak,
};

use crate::assets::{TextAssetError, TextAssets};
use crate::layout::geometry::Point;

use self::hyphen::{
    find_hyphen_breaks, insert_visible_hyphens, shift_offsets, shift_ranges, unshift_byte,
};
use self::line_break::{IndentSpec, apply_line_breaking, layout_end_extent, line_end_extent};
use self::opentype::{
    SYNTHETIC_SMALL_CAPS_SCALE, SyntheticCapsMode, determine_synthetic_caps, resolve_font_features,
    resolve_font_variations,
};
use self::transform::{PreparedText, SourceMap, last_visible_byte, prepare_text};

/// 正文与控件的默认字号（ADR-0075：默认 `16pt`）；所有几何使用逻辑像素。
pub(crate) const FONT_SIZE: f32 = 16.0;
/// 未声明字重时的默认值。
pub(crate) const FONT_WEIGHT: u16 = 400;
const LINE_HEIGHT: f32 = 1.5;

/// 断行结果的容差：Parley 的 advance 是 `f32`，同一行可能在末位抖动。
pub(crate) const WIDTH_EPSILON: f32 = 0.01;
/// 合成斜体/倾斜倾角上限（度）：`±90°` 在 `f32` 下 `tan(90°)` 溢出为负值且斜切矩阵奇异，
/// 在整形产出、包围盒外扩与字形绘制三处共享同一有限上界以保证一致且无奇异变换。
pub(crate) const MAX_SYNTHETIC_OBLIQUE_DEG: f32 = 85.0;

/// 一次整形使用的全部排版输入（全 `Copy + PartialEq`）。
///
/// 全部字段均进入缓存身份与增量布局比较，保证任意排版属性变化都不会错误复用旧布局或旧绘制记录。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextStyle {
    pub(crate) size: f32,
    pub(crate) weight: u16,
    /// 行高相对字号的倍数。
    pub(crate) line_height: f32,
    /// 行在文本盒内的水平对齐（支持逻辑/物理对齐与 `justify`）。
    pub(crate) align: TextAlignVal,
    /// 装饰线；只影响绘制。
    pub(crate) decoration: TextDecoration,
    /// 字距；按最终字号解析成逻辑点。
    pub(crate) letter_spacing: StyleLetterSpacing,
    /// 词距（`normal` / 像素 / 相对空格宽度的百分比）。
    pub(crate) word_spacing: SpacingVal,
    /// 单词内部断行规则。
    pub(crate) word_break: WordBreak,
    /// 软换行开关。
    pub(crate) text_wrap: TextWrapMode,
    /// 排版断行策略（`auto` / `balance` / `pretty` / `stable`）。
    pub(crate) text_wrap_style: TextWrapStyleVal,
    /// 空白折叠策略（`TextStyle::DEFAULT` 保持 `Preserve` 以兼容直接构造的旧调用方；
    /// 级联路径由 `ComputedStyle` 覆写为 CSS 初始值 `Collapse`）。
    pub(crate) white_space_collapse: WhiteSpaceCollapseVal,
    /// 长词的紧急断行策略。
    pub(crate) overflow_wrap: OverflowWrap,
    /// 连字符断词策略（`none` / `manual` / `auto`）。
    pub(crate) hyphens: HyphensVal,
    /// 制表位宽度（空格倍数或像素长度）。
    pub(crate) tab_size: TabSizeVal,
    /// 首行（或 `hanging` / `each-line`）缩进。
    pub(crate) text_indent: LengthPercentage,
    /// `text-indent` 关键字标志（`hanging` / `each-line`）。
    pub(crate) text_indent_flags: TextIndentFlags,
    /// 文本大小写与全角/假名变换。
    pub(crate) text_transform: TextTransformVal,
    /// 最大显示行数；与溢出策略一起决定是否截断。
    pub(crate) line_clamp: Option<u16>,
    /// 溢出收尾方式（`clip` / `ellipsis` / 自定义串）。
    pub(crate) text_overflow: TextOverflowVal,
    /// 驻留字体族回退链句柄（`FontFamilyId::DEFAULT_SANS` 表示沿用默认/资产主家族）。
    pub(crate) font_family: FontFamilyId,
    /// `font-style`（正常 / 斜体 / 倾斜）。
    pub(crate) font_style: FontStyleVal,
    /// `font-style: oblique <angle>` 显式倾角（百分之一度，0 表示未指定角度）。
    pub(crate) font_oblique_angle_cdeg: i16,
    /// `font-stretch`（默认 `100%`）。
    pub(crate) font_stretch: FixedPercent,
    /// `font-variant-caps` 小型大写/标题大写策略。
    pub(crate) font_variant_caps: FontVariantCapsVal,
    /// `font-variant-numeric` OpenType 数字特性位掩码。
    pub(crate) font_variant_numeric: FontVariantNumericFlags,
    /// `font-feature-settings` 驻留句柄。
    pub(crate) font_features: FontFeatureSettingsId,
    /// `font-variation-settings` 驻留句柄。
    pub(crate) font_variations: FontVariationSettingsId,
    /// `-webkit-font-smoothing` 渲染微调/抗锯齿策略。
    pub(crate) font_smoothing: FontSmoothingVal,
    /// 段落基础书写方向（决定 RTL `text-indent`、`justify` 与逻辑对齐基准）。
    pub(crate) direction: Direction,
}

impl TextStyle {
    pub(crate) const DEFAULT: Self = Self {
        size: FONT_SIZE,
        weight: FONT_WEIGHT,
        line_height: LINE_HEIGHT,
        align: TextAlignVal::Start,
        decoration: TextDecoration::None,
        letter_spacing: StyleLetterSpacing::from_fixed(0),
        word_spacing: SpacingVal::Normal,
        word_break: WordBreak::Normal,
        text_wrap: TextWrapMode::Wrap,
        text_wrap_style: TextWrapStyleVal::Auto,
        white_space_collapse: WhiteSpaceCollapseVal::Preserve,
        overflow_wrap: OverflowWrap::Normal,
        hyphens: HyphensVal::Manual,
        tab_size: TabSizeVal::Number(zenui_style::cascade::FixedFactor::from_raw(8_000_000)),
        text_indent: LengthPercentage::Px(FixedPx::ZERO),
        text_indent_flags: TextIndentFlags::NONE,
        text_transform: TextTransformVal::None,
        line_clamp: None,
        text_overflow: TextOverflowVal::Clip,
        font_family: FontFamilyId::DEFAULT_SANS,
        font_style: FontStyleVal::Normal,
        font_oblique_angle_cdeg: 0,
        font_stretch: FixedPercent::HUNDRED,
        font_variant_caps: FontVariantCapsVal::Normal,
        font_variant_numeric: FontVariantNumericFlags::NORMAL,
        font_features: FontFeatureSettingsId::NORMAL,
        font_variations: FontVariationSettingsId::NORMAL,
        font_smoothing: FontSmoothingVal::Auto,
        direction: Direction::Ltr,
    };

    /// 生效的行数上限：显式 `line-clamp`，或单行不换行时的 `ellipsis` / 自定义截断串。
    fn line_limit(self) -> Option<usize> {
        if let Some(lines) = self.line_clamp {
            return Some(usize::from(lines.max(1)));
        }
        (self.text_overflow != TextOverflowVal::Clip && self.text_wrap == TextWrapMode::NoWrap)
            .then_some(1)
    }

    /// 截断时的收尾文本；`Clip` 截断不追加任何字符。
    fn truncation_suffix(self) -> &'static str {
        match self.text_overflow {
            TextOverflowVal::Clip => "",
            TextOverflowVal::Ellipsis => "\u{2026}",
            TextOverflowVal::Custom(id) => id.as_str(),
        }
    }

    /// 给定容器宽度，解析最终逻辑像素缩进量。
    pub(crate) fn resolved_indent_px(self, container_width: f32) -> f32 {
        let basis = if container_width.is_finite() {
            container_width.max(0.0)
        } else {
            0.0
        };
        let px = self.text_indent.resolve_px(basis);
        if px.is_finite() { px } else { 0.0 }
    }
}

fn alignment(align: TextAlignVal) -> Alignment {
    match align {
        TextAlignVal::Start => Alignment::Start,
        TextAlignVal::Left => Alignment::Left,
        TextAlignVal::Center => Alignment::Center,
        TextAlignVal::Right => Alignment::Right,
        TextAlignVal::End => Alignment::End,
        TextAlignVal::Justify => Alignment::Justify,
    }
}

fn parley_word_break(word_break: WordBreak) -> ParleyWordBreak {
    match word_break {
        WordBreak::Normal => ParleyWordBreak::Normal,
        WordBreak::BreakAll => ParleyWordBreak::BreakAll,
        WordBreak::KeepAll => ParleyWordBreak::KeepAll,
    }
}

fn parley_wrap(text_wrap: TextWrapMode) -> ParleyWrapMode {
    match text_wrap {
        TextWrapMode::Wrap => ParleyWrapMode::Wrap,
        TextWrapMode::NoWrap => ParleyWrapMode::NoWrap,
    }
}

fn parley_overflow_wrap(overflow_wrap: OverflowWrap) -> ParleyOverflowWrap {
    match overflow_wrap {
        OverflowWrap::Normal => ParleyOverflowWrap::Normal,
        OverflowWrap::BreakWord => ParleyOverflowWrap::BreakWord,
        OverflowWrap::Anywhere => ParleyOverflowWrap::Anywhere,
    }
}

fn parley_white_space_collapse(collapse: WhiteSpaceCollapseVal) -> ParleyWhiteSpaceCollapse {
    match collapse {
        WhiteSpaceCollapseVal::Collapse => ParleyWhiteSpaceCollapse::Collapse,
        WhiteSpaceCollapseVal::Preserve | WhiteSpaceCollapseVal::PreserveSpaces => {
            ParleyWhiteSpaceCollapse::Preserve
        }
        WhiteSpaceCollapseVal::PreserveBreaks => ParleyWhiteSpaceCollapse::PreserveBreaks,
        WhiteSpaceCollapseVal::BreakSpaces => ParleyWhiteSpaceCollapse::BreakSpaces,
    }
}

fn parley_base_direction(direction: Direction) -> BaseDirection {
    match direction {
        Direction::Ltr => BaseDirection::Ltr,
        Direction::Rtl => BaseDirection::Rtl,
    }
}

/// Taffy 文本 leaf 的测量上下文：文本内容与整形样式。
#[derive(Clone, PartialEq)]
pub(crate) struct TextContext {
    pub(crate) text: String,
    pub(crate) style: TextStyle,
}

impl TextContext {
    pub(crate) fn new(text: String, style: TextStyle) -> Self {
        Self { text, style }
    }
}

/// 显示文本中的字符范围；构造时规范化顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CharRange {
    start: usize,
    end: usize,
}

impl CharRange {
    pub(crate) fn new(start: usize, end: usize) -> Self {
        if start <= end {
            Self { start, end }
        } else {
            Self {
                start: end,
                end: start,
            }
        }
    }

    const fn is_empty(self) -> bool {
        self.start == self.end
    }

    pub(crate) const fn start(self) -> usize {
        self.start
    }

    pub(crate) const fn end(self) -> usize {
        self.end
    }
}

/// 字体度量探针缓存键（用于缓存空格/连字符前进宽与原生 GSUB 探测）。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FontProbeKey {
    font_family: FontFamilyId,
    size_bits: u32,
    weight: u16,
    font_style: FontStyleVal,
    font_oblique_angle_cdeg: i16,
    font_stretch: FixedPercent,
    letter_spacing: i16,
    font_variant_numeric: FontVariantNumericFlags,
    font_features: FontFeatureSettingsId,
    font_variations: FontVariationSettingsId,
}

impl FontProbeKey {
    fn from_style(style: TextStyle) -> Self {
        Self {
            font_family: style.font_family,
            size_bits: style.size.to_bits(),
            weight: style.weight,
            font_style: style.font_style,
            font_oblique_angle_cdeg: style.font_oblique_angle_cdeg,
            font_stretch: style.font_stretch,
            letter_spacing: style.letter_spacing.fixed(),
            font_variant_numeric: style.font_variant_numeric,
            font_features: style.font_features,
            font_variations: style.font_variations,
        }
    }
}

#[derive(Clone)]
struct FontProbeCache {
    space_advance: f32,
    hyphen_advance: f32,
    primary_font: Option<FontData>,
}

/// 两级零分配查询缓存：外层按纯 `Copy` 样式/宽度键分桶，内层按 `&str` 零堆分配查询 `Box<str>`。
struct TwoLevelCache<K, V> {
    buckets: HashMap<K, HashMap<Box<str>, V>>,
    len: usize,
}

impl<K: Eq + Hash, V> TwoLevelCache<K, V> {
    fn new() -> Self {
        Self {
            buckets: HashMap::new(),
            len: 0,
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn clear(&mut self) {
        self.buckets.clear();
        self.len = 0;
    }

    fn get(&self, key: &K, text: &str) -> Option<&V> {
        self.buckets.get(key)?.get(text)
    }

    fn get_mut(&mut self, key: &K, text: &str) -> Option<&mut V> {
        self.buckets.get_mut(key)?.get_mut(text)
    }

    fn insert(&mut self, key: K, text: &str, value: V) {
        let inner = self.buckets.entry(key).or_default();
        if let Some(existing) = inner.get_mut(text) {
            *existing = value;
        } else {
            inner.insert(Box::from(text), value);
            self.len += 1;
        }
    }

    #[cfg(test)]
    fn take(&mut self, key: &K, text: &str) -> Option<V> {
        let (value, empty) = {
            let inner = self.buckets.get_mut(key)?;
            let value = inner.remove(text)?;
            (value, inner.is_empty())
        };
        if empty {
            self.buckets.remove(key);
        }
        self.len -= 1;
        Some(value)
    }
}

struct PrebreakEntry {
    prepared: Arc<PreparedText>,
    layout: Layout<()>,
}

/// 贪心断行有效宽区间条目：任意落在 `[w_min, w_max]` 内的可用宽度复用同一份已整形布局。
#[derive(Clone)]
struct IntervalShapedEntry {
    w_min: f32,
    w_max: f32,
    shaped: ShapedText,
}

/// 全对齐通用的单行未换行测量缓存条目（`measure()` 不暴露字形水平偏移，所有对齐模式共享）。
#[derive(Clone, Copy)]
struct SingleLineMeasure {
    needed_width: f32,
    end_extent: f32,
    content_min: f32,
    height: f32,
    baseline: f32,
}

/// Windows 注册表/字体目录核实缺席字体白名单来源：支持直接传入已解析列表或延迟到首次
/// 遇到非内置命名族时才触发的一次性探测回调，避免未渲染 `font-mono` 的启动期扫描注册表。
#[cfg(windows)]
enum VerifiedAbsentFonts {
    Resolved(Arc<[String]>),
    Lazy(fn() -> Arc<[String]>),
}

#[cfg(windows)]
impl VerifiedAbsentFonts {
    fn contains_ignore_ascii_case(&mut self, name: &str) -> bool {
        if let Self::Lazy(probe) = *self {
            *self = Self::Resolved(probe());
        }
        match self {
            Self::Resolved(list) => list.iter().any(|absent| absent.eq_ignore_ascii_case(name)),
            Self::Lazy(_) => unreachable!("lazy absent-fonts probe just resolved"),
        }
    }
}

pub(crate) struct TextShaper {
    fonts: FontContext,
    layouts: LayoutContext<()>,
    /// 配置资产时的家族列表；`None` 表示沿用集合的默认家族。
    family: Option<Vec<FontFamilyName<'static>>>,
    /// 通过 `TextAssets` 显式登记的字体族白名单；`None` 表示未配置资产（沿用系统集合）。
    registered_fonts: Option<Arc<[String]>>,
    /// Windows 启动快路径是否尚未触发全量 DirectWrite 系统字体枚举（首次遇非拉丁/特殊家族时惰性加载）。
    #[cfg(windows)]
    system_fonts_deferred: bool,
    /// Windows 启动快路径已注册进局部 `Collection` 的字形面位掩码（按需惰性注册，启动仅读 2 面）。
    #[cfg(windows)]
    boot_registered_mask: u16,
    /// 宿主经 Windows 注册表核实未安装的等宽前缀家族（如 `SFMono-Regular`/`Menlo`/`Monaco`），
    /// 允许 Tailwind `font-mono` 在未安装这些字体时安全命中 `Consolas` 而零 DirectWrite 扫描。
    #[cfg(windows)]
    verified_absent_families: VerifiedAbsentFonts,
    /// 可选宿主注入的动态按需系统字体解析状态（关闭 `system-fonts` 时取代静态 `dwrite.dll` 导入）。
    dynamic_system_fonts: Option<DynamicSystemFontState>,
    /// 逐 `FontFamilyId` 缓存的 Parley 家族列表。
    family_lists: HashMap<FontFamilyId, Vec<FontFamilyName<'static>>>,
    /// 应用提供的分词语料；`None` 表示使用编译进二进制的词典。
    dictionary: Option<Arc<dyn DictionaryProvider>>,
    /// 应用提供的自动断词连字符提供器；`None` 表示使用内置纯 Rust 英文 Liang 引擎。
    hyphenator: Option<Arc<dyn HyphenationProvider>>,
    /// 字体探针缓存（空格宽、连字符宽、首可用字体 GSUB 检测）。
    probes: HashMap<FontProbeKey, FontProbeCache>,
    /// 未断行内容宽度缓存（命中零堆分配）。
    metrics: TwoLevelCache<TextStyleKey, ContentWidths>,
    /// 非破坏性预断行 Parley 布局缓存：跨拖拽宽度复用已整形 `Layout<()>`，消除重复 HarfRust 整形。
    prebreak: TwoLevelCache<TextStyleKey, PrebreakEntry>,
    /// 精确宽度键已断行布局缓存（用于居中/右对齐/平衡断行/连字符/截断等非宽区间场景）。
    shaped: TwoLevelCache<(TextStyleKey, u32), ShapedText>,
    /// 贪心断行 `[w_min, w_max]` 宽区间复用缓存：拖拽缩放期间每 `(style_key, text)` 仅存极少区间，
    /// 避免逐像素插入导致 `shaped` 触顶全清。
    interval_shaped: TwoLevelCache<TextStyleKey, Vec<IntervalShapedEntry>>,
    /// 全对齐通用的单行未换行 `measure()` O(1) 缓存（覆盖居中按钮/右对齐/RTL 等全部单行标签）。
    single_line_measured: TwoLevelCache<TextStyleKey, SingleLineMeasure>,
    /// Taffy 重复测量缓存（用于 `MinContent`/`MaxContent` 与多行/窄宽测量）。
    measured: TwoLevelCache<(TextStyleKey, Option<u32>, AvailableKey), MeasureResult>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TextStyleKey {
    size_bits: u32,
    weight: u16,
    line_height_bits: u32,
    align: TextAlignVal,
    decoration: TextDecoration,
    letter_spacing: i16,
    word_spacing: SpacingVal,
    word_break: WordBreak,
    text_wrap: TextWrapMode,
    text_wrap_style: TextWrapStyleVal,
    white_space_collapse: WhiteSpaceCollapseVal,
    overflow_wrap: OverflowWrap,
    hyphens: HyphensVal,
    tab_size: TabSizeVal,
    text_indent: LengthPercentage,
    text_indent_flags: TextIndentFlags,
    text_transform: TextTransformVal,
    text_overflow: TextOverflowVal,
    line_clamp: Option<u16>,
    font_family: FontFamilyId,
    font_style: FontStyleVal,
    font_oblique_angle_cdeg: i16,
    font_stretch: FixedPercent,
    font_variant_caps: FontVariantCapsVal,
    font_variant_numeric: FontVariantNumericFlags,
    font_features: FontFeatureSettingsId,
    font_variations: FontVariationSettingsId,
    font_smoothing: FontSmoothingVal,
    direction: Direction,
}

impl TextStyleKey {
    fn from_style(style: TextStyle) -> Self {
        Self {
            size_bits: style.size.to_bits(),
            weight: style.weight,
            line_height_bits: style.line_height.to_bits(),
            align: style.align,
            decoration: style.decoration,
            letter_spacing: style.letter_spacing.fixed(),
            word_spacing: style.word_spacing,
            word_break: style.word_break,
            text_wrap: style.text_wrap,
            text_wrap_style: style.text_wrap_style,
            white_space_collapse: style.white_space_collapse,
            overflow_wrap: style.overflow_wrap,
            hyphens: style.hyphens,
            tab_size: style.tab_size,
            text_indent: style.text_indent,
            text_indent_flags: style.text_indent_flags,
            text_transform: style.text_transform,
            text_overflow: style.text_overflow,
            line_clamp: style.line_clamp,
            font_family: style.font_family,
            font_style: style.font_style,
            font_oblique_angle_cdeg: style.font_oblique_angle_cdeg,
            font_stretch: style.font_stretch,
            font_variant_caps: style.font_variant_caps,
            font_variant_numeric: style.font_variant_numeric,
            font_features: style.font_features,
            font_variations: style.font_variations,
            font_smoothing: style.font_smoothing,
            direction: style.direction,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum AvailableKey {
    MinContent,
    MaxContent,
    Definite(u32),
}

impl AvailableKey {
    const fn new(available: AvailableSpace) -> Self {
        match available {
            AvailableSpace::MinContent => Self::MinContent,
            AvailableSpace::MaxContent => Self::MaxContent,
            AvailableSpace::Definite(width) => Self::Definite(width.to_bits()),
        }
    }
}

#[derive(Clone, Copy)]
struct MeasureResult {
    size: TaffySize<f32>,
    baseline: f32,
}

/// 每个缓存达到上限时整体清空，避免无界增长。
const METRICS_LIMIT: usize = 8192;
const PREBREAK_LIMIT: usize = 2048;
const SHAPED_LIMIT: usize = 16384;
const INTERVAL_SHAPED_LIMIT: usize = 4096;
const MAX_INTERVALS_PER_TEXT: usize = 4;
const SINGLE_LINE_MEASURE_LIMIT: usize = 8192;
const MEASURE_LIMIT: usize = 65536;
const PROBE_LIMIT: usize = 1024;

#[inline]
fn indent_depends_on_width(style: TextStyle) -> bool {
    !matches!(style.text_indent, LengthPercentage::Px(_))
}

/// 判定给定样式与文本是否满足贪心 `[w_min, w_max]` 宽区间复用前提（LTR 左锚定、无双向重排、
/// 非负字距/词距、非全局 DP 均衡/美化断行、缩进不依赖容器宽度）。
fn is_left_anchored_interval_eligible(style: TextStyle, text: &str) -> bool {
    let left_anchored = style.direction == Direction::Ltr
        && matches!(style.align, TextAlignVal::Left | TextAlignVal::Start);
    let non_negative_word_spacing = match style.word_spacing {
        SpacingVal::Normal => true,
        SpacingVal::Px(px) => px.to_f32_px() >= 0.0,
        SpacingVal::Percent(pct) => pct.to_f32_ratio() >= 0.0,
        SpacingVal::Calc(_) => false,
    };
    if !left_anchored
        || style.letter_spacing.fixed() < 0
        || !non_negative_word_spacing
        || indent_depends_on_width(style)
        || !matches!(
            style.text_wrap_style,
            TextWrapStyleVal::Auto | TextWrapStyleVal::Stable
        )
    {
        return false;
    }
    if text.is_ascii() {
        return true;
    }
    !text.chars().any(|c| {
        matches!(
            c,
            '\u{0590}'..='\u{08FF}'
                | '\u{200F}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FB1D}'..='\u{FEFF}'
                | '\u{10800}'..='\u{10FFF}'
                | '\u{1E800}'..='\u{1EEFF}'
        )
    })
}

/// 保守估算下一行首个不可分割断行单元的前进宽度（用于推导贪心断行的安全上界 `w_max`）。
///
/// 在 `word-break: normal` 且非 `overflow-wrap: anywhere` 且无候选连字符断点时，连续 ASCII
/// 字母数字串不存在内部 UAX-14 常规断点，可整词累加；若遇负前进宽度（避免高估上界）直接返回 `None`。
fn conservative_first_break_unit_advance(
    line: &parley::Line<'_, ()>,
    display: &str,
    style: TextStyle,
) -> Option<f32> {
    let allow_ascii_word =
        style.word_break == WordBreak::Normal && style.overflow_wrap != OverflowWrap::Anywhere;
    let mut adv = 0.0_f32;
    let mut started = false;
    for item in line.items() {
        match item {
            PositionedLayoutItem::InlineBox(ib) => {
                if !started {
                    return (ib.width >= 0.0 && ib.width.is_finite()).then_some(ib.width);
                }
                break;
            }
            PositionedLayoutItem::GlyphRun(gr) => {
                for cluster in gr.run().visual_clusters() {
                    let c_adv = cluster.advance();
                    if !c_adv.is_finite() || c_adv < 0.0 {
                        return None;
                    }
                    let range = cluster.text_range();
                    let slice = display.get(range).unwrap_or("");
                    let is_ascii_word_cluster =
                        !slice.is_empty() && slice.bytes().all(|b| b.is_ascii_alphanumeric());
                    if !started {
                        started = true;
                        adv += c_adv;
                        if !allow_ascii_word || !is_ascii_word_cluster {
                            return Some(adv);
                        }
                    } else if is_ascii_word_cluster {
                        adv += c_adv;
                    } else {
                        return Some(adv);
                    }
                }
            }
        }
    }
    Some(adv)
}

/// 对已完成的贪心布局计算安全复用宽区间 `[w_min, w_max]`；存在截断、紧急断词、候选连字符或
/// 退化边界时返回 `None`。
fn compute_greedy_width_interval(
    shaped: &ShapedText,
    width: f32,
    style: TextStyle,
    has_hyphen_points: bool,
) -> Option<(f32, f32)> {
    if shaped.is_truncated() || has_hyphen_points {
        return None;
    }
    let layout = shaped.layout();
    let line_count = layout.len();
    if line_count == 0 {
        return Some((0.0, f32::INFINITY));
    }
    let max_ext = layout_end_extent(layout);
    if line_count == 1 {
        let line = layout.get(0)?;
        if line.break_reason() == BreakReason::Emergency {
            return None;
        }
        let m = line.metrics();
        if m.hanging_advance > 0.0 {
            return None;
        }
        let full_adv = (m.advance + m.indent.max(0.0)).max(m.advance);
        let needed = max_ext.max(full_adv);
        if needed <= width + WIDTH_EPSILON {
            return Some((needed + WIDTH_EPSILON, f32::INFINITY));
        }
        return None;
    }
    let display = shaped.shaped_text_str();
    let mut w_min = max_ext + 0.1;
    let mut w_max = f32::INFINITY;
    for i in 0..line_count {
        let line = layout.get(i)?;
        match line.break_reason() {
            BreakReason::Emergency => return None,
            BreakReason::Regular => {
                let next_line = layout.get(i + 1)?;
                let mi = line.metrics();
                let next_unit_adv =
                    conservative_first_break_unit_advance(&next_line, display, style)?;
                if next_unit_adv <= 0.0 {
                    return None;
                }
                let safety = if mi.hanging_advance > 0.0 { 0.1 } else { 1.0 };
                let upper = mi.advance + mi.indent + next_unit_adv - safety;
                w_max = w_max.min(upper);
            }
            BreakReason::Explicit | BreakReason::None => {
                // 显式换行或末行上的保留尾随空白按 `overflow` 条件挂起，随容器宽度变化；
                // 已挂起时拒绝缓存，未挂起时抬升 `w_min` 至 `advance + indent` 之上保证区间内零挂起。
                let mi = line.metrics();
                if mi.hanging_advance > 0.0 {
                    return None;
                }
                if mi.advance > 0.0 {
                    let full_adv = (mi.advance + mi.indent.max(0.0)).max(mi.advance);
                    w_min = w_min.max(full_adv + 0.1);
                }
            }
        }
    }
    (w_min.is_finite() && w_min <= width && width <= w_max && w_min <= w_max)
        .then_some((w_min, w_max))
}

#[cfg(windows)]
mod win_boot_fonts;

impl TextShaper {
    pub(crate) fn new() -> Self {
        #[cfg(windows)]
        {
            Self::new_windows(Arc::from([] as [String; 0]), None)
        }
        #[cfg(not(windows))]
        {
            Self::from_fonts(FontContext::new(), None, None, None, None)
        }
    }

    /// 使用宿主经 Windows 注册表核实未安装的字体家族白名单与可选动态系统字体提供器构建启动快路径整形器。
    #[cfg(windows)]
    pub(crate) fn new_windows(
        verified_absent_families: Arc<[String]>,
        system_font_provider: Option<Arc<dyn SystemFontProvider>>,
    ) -> Self {
        Self::new_windows_with_absent(
            VerifiedAbsentFonts::Resolved(verified_absent_families),
            system_font_provider,
        )
    }

    /// 使用延迟缺席字体探测回调与可选动态系统字体提供器构建启动快路径整形器：
    /// 仅在首次遇到非 `Segoe UI`/`Consolas` 命名族时调用 `absent_probe`，冷启动默认零注册表扫描。
    #[cfg(windows)]
    pub(crate) fn new_windows_lazy_absent(
        absent_probe: fn() -> Arc<[String]>,
        system_font_provider: Option<Arc<dyn SystemFontProvider>>,
    ) -> Self {
        Self::new_windows_with_absent(
            VerifiedAbsentFonts::Lazy(absent_probe),
            system_font_provider,
        )
    }

    #[cfg(windows)]
    fn new_windows_with_absent(
        verified_absent_families: VerifiedAbsentFonts,
        system_font_provider: Option<Arc<dyn SystemFontProvider>>,
    ) -> Self {
        if let Some(boot) = win_boot_fonts::get()
            && let Some((fonts, registered_mask)) = boot.build_context()
        {
            // 延迟 DirectWrite 全量系统字体扫描至首次遇到非覆盖字符/非内置家族，
            // 启动阶段仅读取 `segoeui.ttf` + `seguisb.ttf`，其余 Segoe UI/Consolas 字形面按需惰性注册。
            let default_family = Some(vec![FontFamilyName::Named(Cow::Borrowed("Segoe UI"))]);
            let mut shaper = Self::from_fonts(fonts, default_family, None, None, None);
            shaper.system_fonts_deferred = true;
            shaper.boot_registered_mask = registered_mask;
            shaper.verified_absent_families = verified_absent_families;
            shaper.dynamic_system_fonts = system_font_provider.map(DynamicSystemFontState::new);
            return shaper;
        }
        Self::new_windows_without_boot(system_font_provider)
    }

    /// 启动子集字体不可用时的 Windows 整形器回退构造：注入动态提供器时禁用 `parley/system`
    /// 默认扫描，保持提供器隔离不变量。
    #[cfg(windows)]
    pub(crate) fn new_windows_without_boot(
        system_font_provider: Option<Arc<dyn SystemFontProvider>>,
    ) -> Self {
        let default_family = Some(win_boot_fonts::full_default_family());
        let fonts = if system_font_provider.is_some() {
            FontContext {
                collection: parley::fontique::Collection::new(
                    parley::fontique::CollectionOptions {
                        shared: false,
                        system_fonts: false,
                    },
                ),
                source_cache: Default::default(),
            }
        } else {
            FontContext::new()
        };
        let mut shaper = Self::from_fonts(fonts, default_family, None, None, None);
        if let Some(provider) = system_font_provider {
            let mut dyn_state = DynamicSystemFontState::new(provider);
            dyn_state.prime_default_families(&mut shaper.fonts);
            shaper.dynamic_system_fonts = Some(dyn_state);
        }
        shaper
    }

    /// Windows 启动快路径惰性升级：在首次遇到未覆盖字形、Emoji、非常规字重或非内置字体族时，
    /// 一次性切换到完整系统字体集合并清空依赖启动子集的缓存，确保 100% 整形等价。
    #[cfg(windows)]
    fn maybe_load_system_fonts(
        &mut self,
        display: &str,
        style: TextStyle,
        inline_boxes: &[InlineBox],
    ) {
        if !self.system_fonts_deferred {
            return;
        }
        let ok = win_boot_fonts::get().is_some_and(|boot| {
            let absent = &mut self.verified_absent_families;
            boot.try_satisfy_run(
                &mut self.fonts,
                &mut self.boot_registered_mask,
                &mut |name| absent.contains_ignore_ascii_case(name),
                style,
                display,
                inline_boxes,
            )
        });
        if !ok {
            self.load_system_fonts_now();
        }
    }

    #[cfg(windows)]
    fn load_system_fonts_now(&mut self) {
        if !self.system_fonts_deferred {
            return;
        }
        self.system_fonts_deferred = false;
        if let Some(dyn_state) = self.dynamic_system_fonts.as_mut() {
            let mut candidate_fonts = FontContext {
                collection: parley::fontique::Collection::new(
                    parley::fontique::CollectionOptions {
                        shared: false,
                        system_fonts: false,
                    },
                ),
                source_cache: Default::default(),
            };
            let mut candidate_state = DynamicSystemFontState::new(dyn_state.provider_arc());
            if candidate_state.prime_default_families(&mut candidate_fonts) {
                self.fonts = candidate_fonts;
                *dyn_state = candidate_state;
            } else {
                // 动态提供器未能解析默认拉丁/无衬线族（空提供器或仅含 Emoji 等部分提供器）时，
                // 保留并补齐全部静态启动字面，再把提供器可用的部分族增量注册到当前集合，
                // 既维持拉丁/等宽回退不断裂，又保证 `dyn_state` 内部缓存与 `self.fonts` 严格一致。
                if let Some(boot) = win_boot_fonts::get() {
                    for idx in 0..win_boot_fonts::FACE_COUNT {
                        let _ = boot.ensure_registered(
                            &mut self.fonts,
                            &mut self.boot_registered_mask,
                            &[idx],
                            idx >= win_boot_fonts::MONO_400_N,
                        );
                    }
                }
                let _ = dyn_state.prime_default_families(&mut self.fonts);
            }
        } else if cfg!(feature = "system-fonts") {
            self.fonts = FontContext::new();
        } else if let Some(boot) = win_boot_fonts::get() {
            // 无宿主动态提供器且编译期关闭 `system-fonts` 时保留全部可用静态启动面，避免清空回退成无字体集合。
            for idx in 0..win_boot_fonts::FACE_COUNT {
                let _ = boot.ensure_registered(
                    &mut self.fonts,
                    &mut self.boot_registered_mask,
                    &[idx],
                    idx >= win_boot_fonts::MONO_400_N,
                );
            }
        }
        self.family = Some(win_boot_fonts::full_default_family());
        self.family_lists.clear();
        self.probes.clear();
        self.metrics.clear();
        self.prebreak.clear();
        self.shaped.clear();
        self.interval_shaped.clear();
        self.single_line_measured.clear();
        self.measured.clear();
    }

    /// 注册并校验应用资产；失败发生在构造期，不会推迟到绘制。
    pub(crate) fn with_assets(assets: TextAssets) -> Result<Self, TextAssetError> {
        Self::with_assets_and_provider(assets, None)
    }

    /// 注册并校验应用资产，并在启用 `system_fallback` 时接入宿主按需系统字体提供器。
    pub(crate) fn with_assets_and_provider(
        assets: TextAssets,
        provider: Option<Arc<dyn SystemFontProvider>>,
    ) -> Result<Self, TextAssetError> {
        let mut dyn_state = provider.map(DynamicSystemFontState::new);
        let fonts = assets.into_fonts_with_provider(dyn_state.as_mut())?;
        let mut shaper = Self::from_fonts(
            fonts.context,
            Some(fonts.families),
            Some(fonts.registered_families),
            fonts.dictionary,
            fonts.hyphenator,
        );
        if fonts.system_fallback {
            shaper.dynamic_system_fonts = dyn_state;
        }
        Ok(shaper)
    }

    /// 返回通过 `TextAssets` 注册的字体族白名单（未配置资产时为 `None`）。
    pub(crate) fn registered_fonts(&self) -> Option<Arc<[String]>> {
        self.registered_fonts.as_ref().map(Arc::clone)
    }

    /// 查询声明样式首可用字体的下划线粗细（逻辑像素；缺失或无效时返回 `0.0`）。
    pub(crate) fn font_underline_thickness(&mut self, style: TextStyle) -> f32 {
        let probe_style = TextStyle {
            line_height: 1.2,
            align: TextAlignVal::Start,
            decoration: TextDecoration::None,
            letter_spacing: StyleLetterSpacing::from_fixed(0),
            word_spacing: SpacingVal::Normal,
            word_break: WordBreak::Normal,
            text_wrap: TextWrapMode::NoWrap,
            text_wrap_style: TextWrapStyleVal::Auto,
            white_space_collapse: WhiteSpaceCollapseVal::Preserve,
            overflow_wrap: OverflowWrap::Normal,
            hyphens: HyphensVal::None,
            text_indent: LengthPercentage::Px(FixedPx::ZERO),
            text_indent_flags: TextIndentFlags::NONE,
            text_transform: TextTransformVal::None,
            text_overflow: TextOverflowVal::Clip,
            line_clamp: None,
            ..style
        };
        let width = (style.size * 4.0).max(64.0);
        let shaped = self.shape("x", width, probe_style);
        line_geometry(shaped.layout(), Point::ZERO)
            .first()
            .map_or(0.0, |line| line.underline_thickness)
    }

    fn from_fonts(
        fonts: FontContext,
        family: Option<Vec<FontFamilyName<'static>>>,
        registered_fonts: Option<Arc<[String]>>,
        dictionary: Option<Arc<dyn DictionaryProvider>>,
        hyphenator: Option<Arc<dyn HyphenationProvider>>,
    ) -> Self {
        Self {
            fonts,
            layouts: LayoutContext::new(),
            family,
            registered_fonts,
            #[cfg(windows)]
            system_fonts_deferred: false,
            #[cfg(windows)]
            boot_registered_mask: 0,
            #[cfg(windows)]
            verified_absent_families: VerifiedAbsentFonts::Resolved(Arc::from([] as [String; 0])),
            dynamic_system_fonts: None,
            family_lists: HashMap::new(),
            dictionary,
            hyphenator,
            probes: HashMap::new(),
            metrics: TwoLevelCache::new(),
            prebreak: TwoLevelCache::new(),
            shaped: TwoLevelCache::new(),
            interval_shaped: TwoLevelCache::new(),
            single_line_measured: TwoLevelCache::new(),
            measured: TwoLevelCache::new(),
        }
    }

    /// 获取并缓存给定字体样式的空格宽、连字符宽与首可用字体句柄。
    fn probe_font(&mut self, style: TextStyle) -> FontProbeCache {
        let key = FontProbeKey::from_style(style);
        if let Some(cached) = self.probes.get(&key) {
            return cached.clone();
        }
        let probe_style = TextStyle {
            word_spacing: SpacingVal::Normal,
            text_wrap: TextWrapMode::NoWrap,
            white_space_collapse: WhiteSpaceCollapseVal::Preserve,
            font_variant_caps: FontVariantCapsVal::Normal,
            ..style
        };
        let space_layout = self.build_raw(" ", probe_style, &[], &[], 0.0, None);
        let space_advance = space_layout.calculate_content_widths().max.max(1.0);
        let mut hyphen_layout = self.build_raw("-", probe_style, &[], &[], 0.0, None);
        let hyphen_advance = hyphen_layout.calculate_content_widths().max.max(0.0);
        line_break::break_all_lines_outlined(&mut hyphen_layout, None);
        let primary_font = hyphen_layout
            .lines()
            .next()
            .and_then(|line| line.runs().next())
            .map(|run| run.font().clone());

        let result = FontProbeCache {
            space_advance,
            hyphen_advance,
            primary_font,
        };
        if self.probes.len() >= PROBE_LIMIT {
            self.probes.clear();
        }
        self.probes.insert(key, result.clone());
        result
    }

    fn resolve_word_spacing_px(&mut self, style: TextStyle) -> f32 {
        match style.word_spacing {
            SpacingVal::Normal => 0.0,
            SpacingVal::Px(px) => px.to_f32_px(),
            SpacingVal::Percent(pct) => {
                let space_adv = self.probe_font(style).space_advance;
                pct.to_f32_ratio() * space_adv
            }
            SpacingVal::Calc(lp) => {
                let space_adv = self.probe_font(style).space_advance;
                lp.resolve_px(space_adv)
            }
        }
    }

    /// 若样式启用了可能触发 GSUB 探测或回退的小型大写变体，返回缓存的首选字体。
    fn primary_font_for_caps(&mut self, style: TextStyle) -> Option<FontData> {
        if matches!(
            style.font_variant_caps,
            FontVariantCapsVal::SmallCaps
                | FontVariantCapsVal::AllSmallCaps
                | FontVariantCapsVal::PetiteCaps
                | FontVariantCapsVal::AllPetiteCaps
        ) {
            self.probe_font(style).primary_font
        } else {
            None
        }
    }

    /// 预处理文本：判定是否需要合成小型大写并运行空白折叠/变换/软连字符/制表位管线。
    fn prepare(&mut self, text: &str, style: TextStyle) -> PreparedText {
        let synthetic_caps = if let Some(primary) = self.primary_font_for_caps(style) {
            determine_synthetic_caps(style.font_variant_caps, style.font_features, Some(&primary))
        } else if matches!(
            style.font_variant_caps,
            FontVariantCapsVal::SmallCaps
                | FontVariantCapsVal::AllSmallCaps
                | FontVariantCapsVal::PetiteCaps
                | FontVariantCapsVal::AllPetiteCaps
        ) {
            determine_synthetic_caps(style.font_variant_caps, style.font_features, None)
        } else {
            SyntheticCapsMode::None
        };
        prepare_text(
            text,
            style.white_space_collapse,
            style.text_transform,
            synthetic_caps,
            style.hyphens,
            self.hyphenator.as_deref(),
        )
    }

    /// 为保留模式下的 `\t`（已替换为 `U+FFFC`）计算逐列对齐的 CSS Text 3 制表位宽度。
    fn compute_tab_boxes(
        &mut self,
        display: &str,
        tab_offsets: &[usize],
        small_cap_ranges: &[Range<usize>],
        style: TextStyle,
        word_spacing_px: f32,
        primary_font: Option<&FontData>,
    ) -> Vec<InlineBox> {
        if tab_offsets.is_empty() {
            return Vec::new();
        }
        let space_adv = self.probe_font(style).space_advance + word_spacing_px;
        let tab_stop_px = match style.tab_size {
            TabSizeVal::Number(n) => (n.to_f32() * space_adv.max(0.0)).max(0.0),
            TabSizeVal::Px(px) => px.to_f32_px().max(0.0),
        };
        let mut boxes = Vec::with_capacity(tab_offsets.len());
        let mut col_x = 0.0_f32;
        let mut seg_cursor = 0usize;
        let mut cap_cursor = 0usize;

        for (idx, &tab_byte) in tab_offsets.iter().enumerate() {
            // 若前一段到当前制表符之间跨越了硬换行，重置列坐标至最后一行起点。
            if let Some(rel_nl) = display[seg_cursor..tab_byte].rfind('\n') {
                col_x = 0.0;
                seg_cursor = seg_cursor + rel_nl + 1;
            }
            let seg = &display[seg_cursor..tab_byte];
            if !seg.is_empty() {
                while cap_cursor < small_cap_ranges.len()
                    && small_cap_ranges[cap_cursor].end <= seg_cursor
                {
                    cap_cursor += 1;
                }
                let mut seg_caps = Vec::new();
                let mut scan = cap_cursor;
                while scan < small_cap_ranges.len() && small_cap_ranges[scan].start < tab_byte {
                    let r = &small_cap_ranges[scan];
                    let s = r.start.max(seg_cursor);
                    let e = r.end.min(tab_byte);
                    if s < e {
                        seg_caps.push((s - seg_cursor)..(e - seg_cursor));
                    }
                    if r.end <= tab_byte {
                        cap_cursor = scan + 1;
                    }
                    scan += 1;
                }
                let seg_layout =
                    self.build_raw(seg, style, &seg_caps, &[], word_spacing_px, primary_font);
                col_x += seg_layout.calculate_content_widths().max;
            }
            let tab_w = if tab_stop_px <= 0.0 {
                0.0
            } else {
                let rem = col_x % tab_stop_px;
                let mut adv = tab_stop_px - rem;
                // CSS Text 3：若距下个制表位不足半个空格宽且不在停位起点，推进至再下个制表位。
                if adv < space_adv * 0.5 && rem > 1e-3 {
                    adv += tab_stop_px;
                }
                adv.max(0.0)
            };
            col_x += tab_w;
            boxes.push(InlineBox {
                id: idx as u64,
                kind: InlineBoxKind::InFlow,
                index: tab_byte,
                width: tab_w,
                height: 0.0,
                baseline: None,
                vertical_align: VerticalAlign::BASELINE,
            });
            // `U+FFFC` 占 3 字节 UTF-8。
            seg_cursor = tab_byte + '\u{FFFC}'.len_utf8();
        }
        boxes
    }

    /// 构造底层的 Parley 未断行 `Layout<()>`（单次 HarfRust 整形）。
    fn build_raw(
        &mut self,
        display: &str,
        style: TextStyle,
        small_cap_ranges: &[Range<usize>],
        inline_boxes: &[InlineBox],
        word_spacing_px: f32,
        primary_font: Option<&FontData>,
    ) -> Layout<()> {
        #[cfg(windows)]
        if self.system_fonts_deferred {
            self.maybe_load_system_fonts(display, style, inline_boxes);
        }
        let deferred = {
            #[cfg(windows)]
            {
                self.system_fonts_deferred
            }
            #[cfg(not(windows))]
            {
                false
            }
        };
        if !deferred && let Some(dyn_state) = self.dynamic_system_fonts.as_mut() {
            dyn_state.ensure_for_run(&mut self.fonts, style.font_family, display, inline_boxes);
        }
        let Self {
            fonts,
            layouts,
            family,
            family_lists,
            dictionary,
            dynamic_system_fonts,
            ..
        } = self;
        let explicit_family = (style.font_family != FontFamilyId::DEFAULT_SANS).then(|| {
            family_lists
                .entry(style.font_family)
                .or_insert_with(|| {
                    parley_font_families(style.font_family, dynamic_system_fonts.as_ref())
                })
                .as_slice()
        });
        let mut builder = layouts.ranged_builder(fonts, display, 1.0, true);
        builder.set_base_direction(parley_base_direction(style.direction));
        if let Some(list) = explicit_family
            && !list.is_empty()
        {
            builder.push_default(FontFamily::List(Cow::Borrowed(list)));
        } else if let Some(family) = family {
            builder.push_default(FontFamily::List(Cow::Borrowed(family.as_slice())));
        }
        if let Some(dictionary) = dictionary.as_deref() {
            builder.set_dictionary_provider(Some(dictionary));
        }
        builder.push_default(StyleProperty::FontSize(style.size));
        builder.push_default(StyleProperty::FontWeight(parley::FontWeight::new(
            f32::from(style.weight),
        )));
        if style.font_style != FontStyleVal::Normal {
            builder.push_default(StyleProperty::FontStyle(match style.font_style {
                FontStyleVal::Normal => parley::FontStyle::Normal,
                FontStyleVal::Italic => parley::FontStyle::Italic,
                FontStyleVal::Oblique => parley::FontStyle::Oblique(
                    (style.font_oblique_angle_cdeg != 0)
                        .then(|| f32::from(style.font_oblique_angle_cdeg) / 100.0),
                ),
            }));
        }
        if style.font_stretch != FixedPercent::HUNDRED {
            builder.push_default(StyleProperty::FontWidth(parley::FontWidth::from_ratio(
                style.font_stretch.to_f32_ratio(),
            )));
        }
        let features = resolve_font_features(
            style.font_variant_numeric,
            style.font_variant_caps,
            style.font_features,
            primary_font,
        );
        if !features.is_empty() {
            builder.push_default(StyleProperty::FontFeatures(FontFeatures::List(Cow::Owned(
                features,
            ))));
        }
        let variations = resolve_font_variations(style.font_variations);
        if !variations.is_empty() {
            builder.push_default(StyleProperty::FontVariations(FontVariations::List(
                Cow::Owned(variations),
            )));
        }
        builder.push_default(parley::LineHeight::FontSizeRelative(style.line_height));
        builder.push_default(StyleProperty::LetterSpacing(
            style.letter_spacing.resolve(style.size),
        ));
        if word_spacing_px != 0.0 && word_spacing_px.is_finite() {
            builder.push_default(StyleProperty::WordSpacing(word_spacing_px));
        }
        builder.push_default(StyleProperty::WordBreak(parley_word_break(
            style.word_break,
        )));
        builder.push_default(StyleProperty::TextWrapMode(parley_wrap(style.text_wrap)));
        builder.push_default(StyleProperty::OverflowWrap(parley_overflow_wrap(
            style.overflow_wrap,
        )));
        builder.push_default(StyleProperty::WhiteSpaceCollapse(
            parley_white_space_collapse(style.white_space_collapse),
        ));

        for range in small_cap_ranges {
            if !range.is_empty() && range.end <= display.len() {
                builder.push(
                    StyleProperty::FontSize((style.size * SYNTHETIC_SMALL_CAPS_SCALE).max(0.0)),
                    range.clone(),
                );
            }
        }
        for inline_box in inline_boxes {
            builder.push_inline_box(inline_box.clone());
        }
        builder.build(display)
    }

    /// 预处理并构造完整未断行 `Layout<()>`（含制表位与合成小型大写）。
    fn build_prepared(&mut self, prepared: &PreparedText, style: TextStyle) -> Layout<()> {
        let word_spacing_px = self.resolve_word_spacing_px(style);
        let primary_font = self.primary_font_for_caps(style);
        let tab_boxes = self.compute_tab_boxes(
            &prepared.display,
            &prepared.tab_offsets,
            &prepared.small_cap_ranges,
            style,
            word_spacing_px,
            primary_font.as_ref(),
        );
        self.build_raw(
            &prepared.display,
            style,
            &prepared.small_cap_ranges,
            &tab_boxes,
            word_spacing_px,
            primary_font.as_ref(),
        )
    }

    /// 对 `prepared.display[..prefix_end]`（可选附加截断 `suffix`）执行统一断行、连字符校验与提交。
    ///
    /// 单源服务未截断布局、截断二分候选与回退分支，保证每处合成插入的 `'-'` 均严格落于非末行行尾
    /// 且其后存在可见非空白源字符（绝不残留词中、收尾串前或末行假连字符）。
    #[allow(clippy::too_many_arguments)]
    fn layout_prepared_prefix(
        &mut self,
        prepared: &PreparedText,
        prefix_end: usize,
        suffix: &str,
        width: f32,
        style: TextStyle,
        wrap_style: TextWrapStyleVal,
        allow_hyphens: bool,
        reused_layout: Option<Layout<()>>,
    ) -> LaidOutText {
        let indent = IndentSpec {
            amount_px: style.resolved_indent_px(width),
            flags: style.text_indent_flags,
        };
        let wrap_enabled = style.text_wrap == TextWrapMode::Wrap;
        let align = alignment(style.align);
        let word_spacing_px = self.resolve_word_spacing_px(style);
        let primary_font = self.primary_font_for_caps(style);

        let prefix = &prepared.display[..prefix_end];
        let base_caps: Vec<Range<usize>> = prepared
            .small_cap_ranges
            .iter()
            .filter_map(|r| {
                let s = r.start.min(prefix_end);
                let e = r.end.min(prefix_end);
                (s < e).then_some(s..e)
            })
            .collect();
        let base_tabs: Vec<usize> = prepared
            .tab_offsets
            .iter()
            .copied()
            .filter(|&b| b < prefix_end)
            .collect();
        let base_display = if suffix.is_empty() {
            prefix.to_owned()
        } else {
            let mut s = String::with_capacity(prefix_end + suffix.len());
            s.push_str(prefix);
            s.push_str(suffix);
            s
        };

        let mut layout = match reused_layout {
            Some(existing) if prefix_end == prepared.display.len() && suffix.is_empty() => existing,
            _ => {
                let base_tab_boxes = self.compute_tab_boxes(
                    &base_display,
                    &base_tabs,
                    &base_caps,
                    style,
                    word_spacing_px,
                    primary_font.as_ref(),
                );
                self.build_raw(
                    &base_display,
                    style,
                    &base_caps,
                    &base_tab_boxes,
                    word_spacing_px,
                    primary_font.as_ref(),
                )
            }
        };

        let base_hyphen_points: Vec<usize> = if allow_hyphens && wrap_enabled {
            let prefix_last_vis = last_visible_byte(prefix);
            let cut = prepared
                .hyphen_points
                .partition_point(|&b| b < prefix_last_vis);
            prepared.hyphen_points[..cut].to_vec()
        } else {
            Vec::new()
        };

        // 基于 Parley 真实 UAX-14 机会单元规划候选连字符断点，并在 `apply_line_breaking` 后
        // 严格校验每处合成 `'-'` 均终止非末行且后接可见非空白源字符；未消费断点剪枝收敛。
        if !base_hyphen_points.is_empty() && (width - indent.amount_px.min(0.0)) > 0.0 {
            let hyphen_adv = self.probe_font(style).hyphen_advance;
            let mut active_breaks = find_hyphen_breaks(
                &mut layout,
                &base_display,
                &base_hyphen_points,
                width,
                indent,
                hyphen_adv,
            );
            while !active_breaks.is_empty() {
                let (mut h_display, insertions) = insert_visible_hyphens(prefix, &active_breaks);
                if insertions.is_empty() {
                    break;
                }
                let shifted_visible_end = h_display.len();
                if !suffix.is_empty() {
                    h_display.push_str(suffix);
                }
                let h_map = prepared
                    .map
                    .with_inserted_display_bytes(&prepared.display, &insertions);
                let h_caps = shift_ranges(&base_caps, &insertions);
                let h_tabs = shift_offsets(&base_tabs, &insertions);
                let tab_boxes = self.compute_tab_boxes(
                    &h_display,
                    &h_tabs,
                    &h_caps,
                    style,
                    word_spacing_px,
                    primary_font.as_ref(),
                );
                let mut h_layout = self.build_raw(
                    &h_display,
                    style,
                    &h_caps,
                    &tab_boxes,
                    word_spacing_px,
                    primary_font.as_ref(),
                );
                apply_line_breaking(
                    &mut h_layout,
                    &h_display,
                    width,
                    align,
                    indent,
                    wrap_style,
                    wrap_enabled,
                );
                let non_final_ends: Vec<usize> = h_layout
                    .lines()
                    .take(h_layout.len().saturating_sub(1))
                    .map(|l| l.text_range().end)
                    .collect();
                debug_assert!(non_final_ends.windows(2).all(|w| w[0] <= w[1]));
                let shifted_last_vis = last_visible_byte(&h_display[..shifted_visible_end]);
                let mut shifted_hyphens = Vec::with_capacity(insertions.len());
                let mut surviving = Vec::with_capacity(insertions.len());
                let mut delta = 0usize;
                let mut line_cursor = 0usize;
                for &(orig_pos, ins_len) in &insertions {
                    let shifted_pos = orig_pos + delta;
                    let hyphen_end = shifted_pos + ins_len;
                    delta += ins_len;
                    while line_cursor < non_final_ends.len()
                        && non_final_ends[line_cursor] < hyphen_end
                    {
                        line_cursor += 1;
                    }
                    let terminates_non_final = line_cursor < non_final_ends.len()
                        && non_final_ends[line_cursor] == hyphen_end;
                    if terminates_non_final && hyphen_end < shifted_last_vis {
                        shifted_hyphens.push(shifted_pos);
                        surviving.push(orig_pos);
                    }
                }
                if surviving.len() == insertions.len() {
                    return LaidOutText {
                        layout: h_layout,
                        display: h_display,
                        map: h_map,
                        visible_display_byte: shifted_visible_end,
                        inserted_hyphens: shifted_hyphens,
                    };
                }
                if surviving.len() >= active_breaks.len() {
                    break;
                }
                active_breaks = surviving;
            }
        }

        apply_line_breaking(
            &mut layout,
            &base_display,
            width,
            align,
            indent,
            wrap_style,
            wrap_enabled,
        );
        LaidOutText {
            layout,
            display: base_display,
            map: prepared.map.clone(),
            visible_display_byte: prefix_end,
            inserted_hyphens: Vec::new(),
        }
    }

    fn content_widths(&mut self, text: &str, style: TextStyle) -> ContentWidths {
        let style_key = TextStyleKey::from_style(style);
        if let Some(&content) = self.metrics.get(&style_key, text) {
            return content;
        }
        let prepared = self.prepare(text, style);
        let mut layout = self.build_prepared(&prepared, style);
        let indent = IndentSpec {
            amount_px: style.resolved_indent_px(0.0),
            flags: style.text_indent_flags,
        };
        layout.set_text_indent(indent.amount_px, indent.to_parley_options());
        let content = layout.calculate_content_widths();
        if self.metrics.len() >= METRICS_LIMIT {
            self.metrics.clear();
        }
        self.metrics.insert(style_key, text, content);
        if indent.amount_px == 0.0 {
            if self.prebreak.len() >= PREBREAK_LIMIT {
                self.prebreak.clear();
            }
            self.prebreak.insert(
                style_key,
                text,
                PrebreakEntry {
                    prepared: Arc::new(prepared),
                    layout,
                },
            );
        }
        content
    }

    fn remember_shaped(
        &mut self,
        style_key: TextStyleKey,
        width_bits: u32,
        text: &str,
        shaped: &ShapedText,
    ) {
        if self.shaped.len() >= SHAPED_LIMIT {
            self.shaped.clear();
        }
        self.shaped
            .insert((style_key, width_bits), text, shaped.clone());
    }

    fn remember_interval(
        &mut self,
        style_key: TextStyleKey,
        text: &str,
        w_min: f32,
        w_max: f32,
        shaped: &ShapedText,
    ) {
        let entry = IntervalShapedEntry {
            w_min,
            w_max,
            shaped: shaped.clone(),
        };
        if let Some(list) = self.interval_shaped.get_mut(&style_key, text) {
            if list.len() >= MAX_INTERVALS_PER_TEXT {
                list.remove(0);
            }
            list.push(entry);
            return;
        }
        if self.interval_shaped.len() >= INTERVAL_SHAPED_LIMIT {
            self.interval_shaped.clear();
        }
        self.interval_shaped.insert(style_key, text, vec![entry]);
    }

    /// 按宽度断行并应用行数限制；返回与 caret/selection 共用的显示映射。
    pub(crate) fn shape(&mut self, text: &str, max_width: f32, style: TextStyle) -> ShapedText {
        let width = max_width.max(0.0);
        let style_key = TextStyleKey::from_style(style);
        let width_bits = width.to_bits();
        let interval_eligible = is_left_anchored_interval_eligible(style, text);
        if interval_eligible
            && let Some(intervals) = self.interval_shaped.get(&style_key, text)
            && let Some(hit) = intervals
                .iter()
                .find(|entry| width >= entry.w_min && width <= entry.w_max)
        {
            return hit.shaped.clone();
        }
        if let Some(shaped) = self.shaped.get(&(style_key, width_bits), text) {
            return shaped.clone();
        }
        let (shaped, has_hyphen_points) = self.clamp_shape(text, width, style, style_key);
        if interval_eligible
            && let Some((w_min, w_max)) =
                compute_greedy_width_interval(&shaped, width, style, has_hyphen_points)
        {
            self.remember_interval(style_key, text, w_min, w_max, &shaped);
        } else {
            self.remember_shaped(style_key, width_bits, text, &shaped);
        }
        shaped
    }

    /// 断行完整文本；超出上限时只保留可见前缀，并按需要追加省略号或自定义 `text-overflow` 串。
    ///
    /// 截断二分与回退全部直接基于不可变的 `prepared`（连字符注入前）并复用 [`Self::layout_prepared_prefix`]，
    /// 彻底消除连字符残留、1-to-N 切分、`balance`/`pretty` 欠填充及有符号 `text-indent` 溢出误判。
    fn clamp_shape(
        &mut self,
        text: &str,
        width: f32,
        style: TextStyle,
        style_key: TextStyleKey,
    ) -> (ShapedText, bool) {
        let (prepared, reused_layout) = if let Some(entry) = self.prebreak.get(&style_key, text) {
            (Arc::clone(&entry.prepared), Some(entry.layout.clone()))
        } else {
            let prepared = Arc::new(self.prepare(text, style));
            let base_layout = self.build_prepared(&prepared, style);
            if self.prebreak.len() >= PREBREAK_LIMIT {
                self.prebreak.clear();
            }
            self.prebreak.insert(
                style_key,
                text,
                PrebreakEntry {
                    prepared: Arc::clone(&prepared),
                    layout: base_layout.clone(),
                },
            );
            (prepared, Some(base_layout))
        };
        let has_hyphen_points = !prepared.hyphen_points.is_empty();
        let full_len = prepared.display.len();
        let Some(max_lines) = style.line_limit() else {
            let out = self.layout_prepared_prefix(
                &prepared,
                full_len,
                "",
                width,
                style,
                style.text_wrap_style,
                true,
                reused_layout,
            );
            return (
                ShapedText::whole(out.layout, out.display, out.map, out.inserted_hyphens),
                has_hyphen_points,
            );
        };

        let initial = self.layout_prepared_prefix(
            &prepared,
            full_len,
            "",
            width,
            style,
            style.text_wrap_style,
            true,
            reused_layout,
        );
        if layout_fits(&initial.layout, width, max_lines) {
            return (
                ShapedText::whole(
                    initial.layout,
                    initial.display,
                    initial.map,
                    initial.inserted_hyphens,
                ),
                has_hyphen_points,
            );
        }

        // 若 `balance`/`pretty` 触发了截断，基于贪心布局确定最大可填充截断行，避免前序行均衡欠填充。
        let greedy = if matches!(
            style.text_wrap_style,
            TextWrapStyleVal::Auto | TextWrapStyleVal::Stable
        ) {
            initial
        } else {
            let g = self.layout_prepared_prefix(
                &prepared,
                full_len,
                "",
                width,
                style,
                TextWrapStyleVal::Auto,
                true,
                None,
            );
            if layout_fits(&g.layout, width, max_lines) {
                return (
                    ShapedText::whole(g.layout, g.display, g.map, g.inserted_hyphens),
                    has_hyphen_points,
                );
            }
            g
        };

        let clamped_count = max_lines.min(greedy.layout.len());
        let target_idx = (0..clamped_count)
            .find(|&i| {
                greedy
                    .layout
                    .get(i)
                    .is_some_and(|line| line_end_extent(&line) > width + WIDTH_EPSILON)
            })
            .unwrap_or_else(|| {
                max_lines
                    .saturating_sub(1)
                    .min(greedy.layout.len().saturating_sub(1))
            });

        let target_line = greedy.layout.get(target_idx);
        let raw_start = target_line
            .as_ref()
            .map_or(0, |line| line.text_range().start);
        let raw_end = target_line
            .as_ref()
            .map_or(greedy.display.len(), |line| line.text_range().end);
        let prep_line_start = unshift_byte(raw_start, &greedy.inserted_hyphens).min(full_len);
        let mut prep_line_end = unshift_byte(raw_end, &greedy.inserted_hyphens).min(full_len);
        // 若截断目标行末尾曾被合成连字符切分，将搜索上界延展回 `prepared.display` 当前词尾，
        // 避免单行或末行截断被连字符位提前截短（如 `"a\u{00AD}bcdefgh"` 误截为 `"a…"`）。
        if raw_end > raw_start
            && greedy
                .inserted_hyphens
                .binary_search(&(raw_end - 1))
                .is_ok()
        {
            while prep_line_end < full_len {
                let Some(ch) = prepared.display[prep_line_end..].chars().next() else {
                    break;
                };
                if ch.is_whitespace() || ch == '\u{FFFC}' {
                    break;
                }
                prep_line_end += ch.len_utf8();
            }
        }

        let suffix = style.truncation_suffix();
        let allow_hyphens = max_lines > 1;
        // 严格限定候选截断点落在 `prepared` 源字符边界上，绝不切开 1-to-N 展开（如 `"ß" -> "SS"`）。
        let mut boundaries: Vec<usize> = prepared.display[prep_line_start..prep_line_end]
            .char_indices()
            .map(|(offset, _)| prep_line_start + offset)
            .filter(|&b| prepared.map.is_source_boundary(&prepared.display, b))
            .collect();
        if prepared
            .map
            .is_source_boundary(&prepared.display, prep_line_end)
            && boundaries.last().copied() != Some(prep_line_end)
        {
            boundaries.push(prep_line_end);
        }

        let mut best: Option<(usize, LaidOutText)> = None;
        let mut low = 0usize;
        let mut high = boundaries.len();
        while low < high {
            let middle = (low + high) / 2;
            let prep_end = boundaries[middle];
            let cand = self.layout_prepared_prefix(
                &prepared,
                prep_end,
                suffix,
                width,
                style,
                TextWrapStyleVal::Auto,
                allow_hyphens,
                None,
            );
            if layout_fits(&cand.layout, width, max_lines) {
                best = Some((prep_end, cand));
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if let Some((prep_end, cand)) = best {
            let visible = prepared.map.display_byte_to_source_char(
                &prepared.display,
                prep_end,
                prepared.map.source_chars(),
            );
            return (
                ShapedText::truncated(
                    cand.layout,
                    cand.display,
                    cand.map,
                    cand.visible_display_byte,
                    visible,
                    cand.inserted_hyphens,
                ),
                has_hyphen_points,
            );
        }

        // 收尾串连一行都放不下：保留上一条完整行之前的内容，不追加收尾，同样经 `layout_prepared_prefix` 清净断行。
        let safe_start = prepared
            .map
            .floor_source_boundary(&prepared.display, prep_line_start);
        let fallback = self.layout_prepared_prefix(
            &prepared,
            safe_start,
            "",
            width,
            style,
            TextWrapStyleVal::Auto,
            allow_hyphens,
            None,
        );
        let visible = prepared.map.display_byte_to_source_char(
            &prepared.display,
            safe_start,
            prepared.map.source_chars(),
        );
        (
            ShapedText::truncated(
                fallback.layout,
                fallback.display,
                fallback.map,
                fallback.visible_display_byte,
                visible,
                fallback.inserted_hyphens,
            ),
            has_hyphen_points,
        )
    }

    /// 供 Taffy leaf 测量使用；返回边框盒尺寸与首行 baseline。
    ///
    /// 遵循 CSS Text 4 宽度不变式：`text-wrap: balance | pretty` 仅调整断行，绝不回缩多行文本盒的
    /// 内在测量宽度，确保 `emit()` 收到与 `measure()` 完全一致的可用宽度（零缓存失配与对齐漂移）。
    pub(crate) fn measure(
        &mut self,
        text: &str,
        dimensions: TaffySize<Option<f32>>,
        available: TaffySize<AvailableSpace>,
        style: TextStyle,
    ) -> (TaffySize<f32>, f32) {
        let style_key = TextStyleKey::from_style(style);
        let static_indent = !indent_depends_on_width(style);
        if static_indent
            && let AvailableSpace::Definite(avail) = available.width
            && let Some(&sl) = self.single_line_measured.get(&style_key, text)
        {
            let eff_w = dimensions.width.unwrap_or(avail).max(0.0);
            if eff_w >= sl.needed_width + WIDTH_EPSILON {
                let intrinsic_width = if dimensions.width.is_none() {
                    sl.end_extent.max(sl.content_min.min(avail))
                } else {
                    sl.end_extent
                }
                .ceil();
                return (
                    TaffySize {
                        width: intrinsic_width,
                        height: sl.height,
                    },
                    sl.baseline,
                );
            }
        }
        let key = (
            style_key,
            dimensions.width.map(f32::to_bits),
            AvailableKey::new(available.width),
        );
        if let Some(result) = self.measured.get(&key, text) {
            return (result.size, result.baseline);
        }
        let content = self.content_widths(text, style);
        let width = match available.width {
            AvailableSpace::MinContent => content.min,
            AvailableSpace::MaxContent => content.max,
            AvailableSpace::Definite(available_width) => {
                dimensions.width.unwrap_or(available_width)
            }
        };
        let shaped = self.shape(text, width, style);
        let layout = shaped.layout();
        let end_extent = layout_end_extent(layout);
        let preserves_box_width = matches!(
            style.text_wrap_style,
            TextWrapStyleVal::Balance | TextWrapStyleVal::Pretty
        ) && layout.len() > 1;
        let intrinsic_width = match available.width {
            AvailableSpace::MinContent => content.min,
            AvailableSpace::MaxContent => content.max,
            AvailableSpace::Definite(avail) if dimensions.width.is_none() => {
                let base = end_extent.max(content.min.min(avail));
                if preserves_box_width {
                    base.max(content.max.min(avail))
                } else {
                    base
                }
            }
            AvailableSpace::Definite(_) => end_extent,
        };
        let intrinsic_width = intrinsic_width.ceil();
        let height = layout.height();
        let baseline = layout.first_baseline().unwrap_or(height);
        let result = MeasureResult {
            size: TaffySize {
                width: intrinsic_width,
                height,
            },
            baseline,
        };
        let mut stored_in_single_line = false;
        if static_indent
            && layout.len() <= 1
            && !shaped.is_truncated()
            && layout
                .lines()
                .all(|l| l.break_reason() == BreakReason::None)
        {
            let full_advance = layout.lines().next().map_or(0.0, |line| {
                let m = line.metrics();
                (m.advance + m.indent.max(0.0)).max(m.advance)
            });
            let needed_width = end_extent.max(full_advance).max(content.max);
            if width >= needed_width + WIDTH_EPSILON {
                if self.single_line_measured.len() >= SINGLE_LINE_MEASURE_LIMIT {
                    self.single_line_measured.clear();
                }
                self.single_line_measured.insert(
                    style_key,
                    text,
                    SingleLineMeasure {
                        needed_width,
                        end_extent,
                        content_min: content.min,
                        height,
                        baseline,
                    },
                );
                if matches!(available.width, AvailableSpace::Definite(_)) {
                    stored_in_single_line = true;
                }
            }
        }
        if !stored_in_single_line {
            if self.measured.len() >= MEASURE_LIMIT {
                self.measured.clear();
            }
            self.measured.insert(key, text, result);
        }
        (result.size, result.baseline)
    }
}

struct LaidOutText {
    layout: Layout<()>,
    display: String,
    map: SourceMap,
    visible_display_byte: usize,
    inserted_hyphens: Vec<usize>,
}

fn layout_fits(layout: &Layout<()>, width: f32, max_lines: usize) -> bool {
    layout.len() <= max_lines && layout_end_extent(layout) <= width + WIDTH_EPSILON
}

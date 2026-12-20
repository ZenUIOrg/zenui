//! Parley 文本整形、测量与 caret/selection 几何。

mod color;

pub use color::ColorGlyphFormat;
pub(crate) use color::{ColorGlyphCapabilities, classify as classify_color_glyphs};

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use parley::layout::ContentWidths;
use parley::layout::PositionedLayoutItem;
use parley::{
    Affinity, Alignment, AlignmentOptions, Cursor, DictionaryProvider, FontContext, FontFamily,
    FontFamilyName, GenericFamily, Layout, LayoutContext, OverflowWrap as ParleyOverflowWrap,
    Selection, StyleProperty, TextWrapMode as ParleyWrapMode, WordBreak as ParleyWordBreak,
};
use taffy::prelude::{AvailableSpace, Size as TaffySize};

use zenui_style::cascade::{
    FixedPercent, FontFamilyId, FontFamilyItem, FontStyleVal, FontVariantNumericFlags,
    GenericFontFamily,
};
use zenui_style::{
    LetterSpacing as StyleLetterSpacing, OverflowWrap, TextAlign, TextDecoration, TextOverflow,
    TextWrapMode, WordBreak,
};

use crate::assets::{TextAssetError, TextAssets};
use crate::layout::geometry::{Point, Rect};
use crate::scene::{PositionedGlyph, TextRun};

/// 正文与控件的默认字号（ADR-0075：默认 `16pt`）；所有几何使用逻辑像素。
pub(crate) const FONT_SIZE: f32 = 16.0;
/// 未声明字重时的默认值。
pub(crate) const FONT_WEIGHT: u16 = 400;
const LINE_HEIGHT: f32 = 1.5;

/// 一次整形使用的全部排版输入。
///
/// 字段同时参与整形、断行、测量与缓存键：字距与断行规则改变字形位置，
/// 行数限制与省略号改变可见文本，装饰线只参与绘制但仍进入样式身份，
/// 因此装饰变化不会错误复用另一种绘制结果的场景记录。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextStyle {
    pub(crate) size: f32,
    pub(crate) weight: u16,
    /// 行高相对字号的倍数。
    pub(crate) line_height: f32,
    /// 行在文本盒内的水平对齐。
    pub(crate) align: TextAlign,
    /// 装饰线；只影响绘制。
    pub(crate) decoration: TextDecoration,
    /// 字距；按最终字号解析成逻辑点。
    pub(crate) letter_spacing: StyleLetterSpacing,
    /// 单词内部断行规则。
    pub(crate) word_break: WordBreak,
    /// 软换行开关。
    pub(crate) text_wrap: TextWrapMode,
    /// 长词的紧急断行策略。
    pub(crate) overflow_wrap: OverflowWrap,
    /// 最大显示行数；与溢出策略一起决定是否截断。
    pub(crate) line_clamp: Option<u16>,
    /// 溢出收尾方式。
    pub(crate) text_overflow: TextOverflow,
    /// 驻留字体族回退链句柄（`FontFamilyId::DEFAULT_SANS` 表示沿用默认/资产主家族）。
    pub(crate) font_family: FontFamilyId,
    /// `font-style`（正常 / 斜体 / 倾斜）。
    pub(crate) font_style: FontStyleVal,
    /// `font-style: oblique <angle>` 显式倾角（百分之一度，0 表示未指定角度）。
    pub(crate) font_oblique_angle_cdeg: i16,
    /// `font-stretch`（默认 `100%`）。
    pub(crate) font_stretch: FixedPercent,
    /// `font-variant-numeric` OpenType 数字特性位掩码。
    pub(crate) font_variant_numeric: FontVariantNumericFlags,
}

impl TextStyle {
    pub(crate) const DEFAULT: Self = Self {
        size: FONT_SIZE,
        weight: FONT_WEIGHT,
        line_height: LINE_HEIGHT,
        align: TextAlign::Start,
        decoration: TextDecoration::None,
        letter_spacing: StyleLetterSpacing::from_fixed(0),
        word_break: WordBreak::Normal,
        text_wrap: TextWrapMode::Wrap,
        overflow_wrap: OverflowWrap::Normal,
        line_clamp: None,
        text_overflow: TextOverflow::Clip,
        font_family: FontFamilyId::DEFAULT_SANS,
        font_style: FontStyleVal::Normal,
        font_oblique_angle_cdeg: 0,
        font_stretch: FixedPercent::HUNDRED,
        font_variant_numeric: FontVariantNumericFlags::NORMAL,
    };

    /// 生效的行数上限：显式 `line-clamp`，或 `truncate` 的“不换行 + 省略号”。
    fn line_limit(self) -> Option<usize> {
        if let Some(lines) = self.line_clamp {
            return Some(usize::from(lines.max(1)));
        }
        (self.text_overflow == TextOverflow::Ellipsis && self.text_wrap == TextWrapMode::NoWrap)
            .then_some(1)
    }

    /// 截断时的收尾文本；`Clip` 截断不追加任何字符。
    const fn ellipsis(self) -> &'static str {
        match self.text_overflow {
            TextOverflow::Ellipsis => "\u{2026}",
            TextOverflow::Clip => "",
        }
    }
}

fn alignment(align: TextAlign) -> Alignment {
    match align {
        // 场景在进入整形前已按环境方向把逻辑边解析成物理边；这里的
        // Start/End 只服务直接使用 `TextStyle::DEFAULT` 的调用方。
        TextAlign::Start => Alignment::Start,
        TextAlign::Left => Alignment::Left,
        TextAlign::Center => Alignment::Center,
        TextAlign::Right => Alignment::Right,
        TextAlign::End => Alignment::End,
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

fn parley_font_families(id: FontFamilyId) -> Vec<FontFamilyName<'static>> {
    id.families()
        .iter()
        .map(|item| match *item {
            FontFamilyItem::Named(name) => FontFamilyName::Named(Cow::Borrowed(name)),
            FontFamilyItem::Generic(generic) => FontFamilyName::Generic(match generic {
                GenericFontFamily::Serif => GenericFamily::Serif,
                GenericFontFamily::SansSerif => GenericFamily::SansSerif,
                GenericFontFamily::Monospace => GenericFamily::Monospace,
                GenericFontFamily::Cursive => GenericFamily::Cursive,
                GenericFontFamily::Fantasy => GenericFamily::Fantasy,
                GenericFontFamily::SystemUi => GenericFamily::SystemUi,
                GenericFontFamily::UiSerif => GenericFamily::UiSerif,
                GenericFontFamily::UiSansSerif => GenericFamily::UiSansSerif,
                GenericFontFamily::UiMonospace => GenericFamily::UiMonospace,
                GenericFontFamily::UiRounded => GenericFamily::UiRounded,
                GenericFontFamily::Emoji => GenericFamily::Emoji,
                GenericFontFamily::Math => GenericFamily::Math,
                GenericFontFamily::FangSong => GenericFamily::FangSong,
            }),
        })
        .collect()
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

pub(crate) struct TextShaper {
    fonts: FontContext,
    layouts: LayoutContext<()>,
    /// 配置资产时的家族列表；`None` 表示沿用集合的默认家族。
    family: Option<Vec<FontFamilyName<'static>>>,
    /// 通过 `TextAssets` 显式登记的字体族白名单；`None` 表示未配置资产（沿用系统集合）。
    registered_fonts: Option<Arc<[String]>>,
    /// 逐 `FontFamilyId` 缓存的 Parley 家族列表（从结构化 `FontFamilyId::families()` 零解析投影）。
    family_lists: HashMap<FontFamilyId, Vec<FontFamilyName<'static>>>,
    /// 应用提供的分词语料；`None` 表示使用编译进二进制的词典。
    dictionary: Option<Arc<dyn DictionaryProvider>>,
    /// 未断行 layout 与内容宽度；键包含文本、字号与字重。
    metrics: HashMap<TextKey, TextMetrics>,
    /// 已按宽度断行并应用行数限制的 layout；重复场景构建直接克隆。
    shaped: HashMap<ShapedKey, ShapedText>,
    /// Taffy 会对同一 text leaf 以相同输入重复测量；直接复用尺寸结果。
    measured: HashMap<MeasureKey, MeasureResult>,
}

struct TextMetrics {
    layout: Layout<()>,
    content: ContentWidths,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct TextKey {
    text: String,
    size_bits: u32,
    weight: u16,
    line_height_bits: u32,
    align: TextAlign,
    decoration: TextDecoration,
    letter_spacing: i16,
    word_break: WordBreak,
    text_wrap: TextWrapMode,
    overflow_wrap: OverflowWrap,
    text_overflow: TextOverflow,
    line_clamp: Option<u16>,
    font_family: FontFamilyId,
    font_style: FontStyleVal,
    font_oblique_angle_cdeg: i16,
    font_stretch: FixedPercent,
    font_variant_numeric: FontVariantNumericFlags,
}

impl TextKey {
    fn new(text: &str, style: TextStyle) -> Self {
        Self {
            text: text.to_owned(),
            size_bits: style.size.to_bits(),
            weight: style.weight,
            line_height_bits: style.line_height.to_bits(),
            align: style.align,
            decoration: style.decoration,
            letter_spacing: style.letter_spacing.fixed(),
            word_break: style.word_break,
            text_wrap: style.text_wrap,
            overflow_wrap: style.overflow_wrap,
            text_overflow: style.text_overflow,
            line_clamp: style.line_clamp,
            font_family: style.font_family,
            font_style: style.font_style,
            font_oblique_angle_cdeg: style.font_oblique_angle_cdeg,
            font_stretch: style.font_stretch,
            font_variant_numeric: style.font_variant_numeric,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ShapedKey {
    text: TextKey,
    width_bits: u32,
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

#[derive(Clone, PartialEq, Eq, Hash)]
struct MeasureKey {
    text: TextKey,
    width_bits: Option<u32>,
    available: AvailableKey,
}

#[derive(Clone, Copy)]
struct MeasureResult {
    size: TaffySize<f32>,
    baseline: f32,
}

/// 一次已接受的显示文本整形结果。
///
/// `layout` 的源文本是 [`Self::shaped_text`]：可能比调用方给出的源文本短，
/// 并在末尾带一个省略号。caret、selection 与命中都通过
/// [`Self::source_to_shaped`] 映射，隐藏后缀折叠到可见前缀末尾；省略号
/// 本身不是源文本字符，因此不会产生幻影偏移。
#[derive(Clone)]
pub(crate) struct ShapedText {
    layout: Layout<()>,
    /// 实际参与整形的文本；截断时是可见前缀加收尾省略号。
    shaped_text: String,
    /// 源文本中实际显示的字符数。
    visible: usize,
    /// 源文本字符总数。
    source: usize,
}

impl ShapedText {
    fn whole(layout: Layout<()>, text: &str) -> Self {
        let source = text.chars().count();
        Self {
            layout,
            shaped_text: text.to_owned(),
            visible: source,
            source,
        }
    }

    fn truncated(layout: Layout<()>, shaped_text: String, source: usize, visible: usize) -> Self {
        Self {
            layout,
            shaped_text,
            visible,
            source,
        }
    }

    /// 已接受布局。
    pub(crate) fn layout(&self) -> &Layout<()> {
        &self.layout
    }

    /// 源文本字符总数。
    pub(crate) fn source_chars(&self) -> usize {
        self.source
    }

    /// 源文本中实际显示的字符数；截断前的边界。
    pub(crate) fn visible_chars(&self) -> usize {
        self.visible
    }

    /// 是否以省略号或裁剪丢弃了源文本后缀。
    #[cfg(test)]
    pub(crate) fn is_truncated(&self) -> bool {
        self.visible < self.source
    }

    /// 源字符偏移到整形文本字符偏移：可见前缀之后折叠到前缀末尾。
    fn source_to_shaped(&self, source_char: usize) -> usize {
        source_char.min(self.visible_chars())
    }

    /// 源字符偏移处的整形文本字节偏移。
    fn byte_of_source(&self, source_char: usize) -> usize {
        byte_of_char(&self.shaped_text, self.source_to_shaped(source_char))
    }

    /// 源字符边界处的 caret 矩形；隐藏索引折叠到可见前缀末尾。
    pub(crate) fn caret(&self, origin: Point, source_char: usize) -> Rect {
        caret_at_byte(&self.layout, origin, self.byte_of_source(source_char))
    }

    /// 整形文本中的词区间（源字符偏移，半开）。
    ///
    /// Parley 的分词来自同一份分词语料：应用通过 `TextAssets` 提供词典时，
    /// 中文等复杂脚本按词典切词；未提供时使用编译进二进制的 ICU4X 词典。
    /// 区间按逻辑顺序给出，已折叠到可见前缀——截断后的隐藏后缀不产生词。
    /// 分隔空白与硬换行不属于任何词，因此 Ctrl+Left/Right 会跨过它们落到
    /// 相邻词；双击选择也不会把行尾空白算进词内。
    pub(crate) fn word_ranges(&self) -> Vec<(usize, usize)> {
        let mut clusters: Vec<(usize, usize, bool, bool)> = Vec::new();
        for line in self.layout.lines() {
            for run in line.runs() {
                for cluster in run.clusters() {
                    let range = cluster.text_range();
                    let start = self.shaped_text[..range.start].chars().count();
                    let end = self.shaped_text[..range.end].chars().count();
                    clusters.push((
                        start.min(self.visible),
                        end.min(self.visible),
                        cluster.is_word_boundary(),
                        cluster.is_space_or_nbsp() || cluster.is_hard_line_break(),
                    ));
                }
            }
        }
        // 行与 run 的遍历顺序不承诺逻辑顺序；按源字符偏移排序后，词尾就是
        // 下一条边界或空白簇的起点。
        clusters.sort_unstable_by_key(|cluster| cluster.0);
        clusters.dedup_by_key(|cluster| cluster.0);
        let mut ranges = Vec::new();
        for (index, cluster) in clusters.iter().enumerate() {
            let (start, _, boundary, separator) = *cluster;
            if !boundary || separator {
                continue;
            }
            let end = clusters[index + 1..]
                .iter()
                .find(|next| next.2 || next.3)
                .map_or(self.visible, |next| next.0);
            if start < end {
                ranges.push((start, end));
            }
        }
        ranges
    }

    /// 源文本每个字符边界（含两端）的 caret，索引是源字符偏移。
    pub(crate) fn caret_stops(&self, origin: Point) -> Vec<(usize, Rect)> {
        // 先一次收集整形文本的字节边界；隐藏索引直接复用可见前缀末尾的边界，
        // 每次 caret 都不再线性扫描源文本。
        let boundaries: Vec<usize> = self
            .shaped_text
            .char_indices()
            .map(|(byte, _)| byte)
            .chain(std::iter::once(self.shaped_text.len()))
            .collect();
        (0..=self.source_chars())
            .map(|offset| {
                let byte = boundaries[self.source_to_shaped(offset)];
                (offset, caret_at_byte(&self.layout, origin, byte))
            })
            .collect()
    }

    /// 源字符范围对应的 selection 矩形；隐藏部分折叠到可见前缀后没有几何。
    pub(crate) fn selection(&self, origin: Point, range: CharRange) -> Vec<Rect> {
        if range.is_empty() {
            return Vec::new();
        }
        let anchor = Cursor::from_byte_index(
            &self.layout,
            self.byte_of_source(range.start()),
            Affinity::Downstream,
        );
        let focus = Cursor::from_byte_index(
            &self.layout,
            self.byte_of_source(range.end()),
            Affinity::Downstream,
        );
        Selection::new(anchor, focus)
            .geometry(&self.layout)
            .into_iter()
            .map(|(geometry, _line)| to_rect(geometry, origin))
            .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
            .collect()
    }
}

/// 一行已定位字形覆盖的视觉范围与基线。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineGeometry {
    /// 行基线（含原点的绝对 y）。
    pub(crate) baseline: f32,
    /// 行内字形的最小左缘（含原点）。
    pub(crate) left: f32,
    /// 行内字形的最大右缘（含原点）。
    pub(crate) right: f32,
    /// 字体度量表声明的下划线粗细（逻辑像素；无效或缺失时为 `0.0`）。
    pub(crate) underline_thickness: f32,
}

/// 每一非空文本行的视觉范围；装饰线按这些范围发射。
pub(crate) fn line_geometry(layout: &Layout<()>, origin: Point) -> Vec<LineGeometry> {
    let mut lines = Vec::new();
    for line in layout.lines() {
        let mut baseline = None;
        let mut left = f32::MAX;
        let mut right = f32::MIN;
        let mut underline_thickness = 0.0_f32;
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            baseline.get_or_insert(origin.y + glyph_run.baseline());
            if underline_thickness <= 0.0 {
                let u = glyph_run.run().font_metrics().underline_size;
                if u.is_finite() && u > 0.0 {
                    underline_thickness = u;
                }
            }
            for glyph in glyph_run.positioned_glyphs() {
                left = left.min(origin.x + glyph.x);
                right = right.max(origin.x + glyph.x + glyph.advance);
            }
        }
        if let Some(baseline) = baseline
            && left < right
        {
            lines.push(LineGeometry {
                baseline,
                left,
                right,
                underline_thickness,
            });
        }
    }
    lines
}

/// 每个缓存的条目都包含完整 glyph 数据；达到上限时整体清空，避免无界增长。
const METRICS_LIMIT: usize = 8192;
const SHAPED_LIMIT: usize = 16384;
const MEASURE_LIMIT: usize = 65536;

impl TextShaper {
    pub(crate) fn new() -> Self {
        Self::from_fonts(FontContext::new(), None, None, None)
    }

    /// 注册并校验应用资产；失败发生在构造期，不会推迟到绘制。
    pub(crate) fn with_assets(assets: TextAssets) -> Result<Self, TextAssetError> {
        let fonts = assets.into_fonts()?;
        Ok(Self::from_fonts(
            fonts.context,
            Some(fonts.families),
            Some(fonts.registered_families),
            fonts.dictionary,
        ))
    }

    /// 返回通过 `TextAssets` 注册的字体族白名单（未配置资产时为 `None`）。
    pub(crate) fn registered_fonts(&self) -> Option<Arc<[String]>> {
        self.registered_fonts.as_ref().map(Arc::clone)
    }

    /// 查询声明样式首可用字体的下划线粗细（逻辑像素；缺失或无效时返回 `0.0`）。
    ///
    /// 供祖先 `text-decoration-thickness: from-font` 传播规格在声明元素自身字体上下文中解析，
    /// 不随后代字体族或字号漂移；复用 `shaped` 缓存，单字探针近似零开销。
    pub(crate) fn font_underline_thickness(&mut self, style: TextStyle) -> f32 {
        let probe_style = TextStyle {
            line_height: 1.2,
            align: TextAlign::Start,
            decoration: TextDecoration::None,
            letter_spacing: StyleLetterSpacing::from_fixed(0),
            word_break: WordBreak::Normal,
            text_wrap: TextWrapMode::NoWrap,
            overflow_wrap: OverflowWrap::Normal,
            text_overflow: TextOverflow::Clip,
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
    ) -> Self {
        Self {
            fonts,
            layouts: LayoutContext::new(),
            family,
            registered_fonts,
            family_lists: HashMap::new(),
            dictionary,
            metrics: HashMap::new(),
            shaped: HashMap::new(),
            measured: HashMap::new(),
        }
    }

    fn build(&mut self, text: &str, style: TextStyle) -> Layout<()> {
        let Self {
            fonts,
            layouts,
            family,
            family_lists,
            dictionary,
            ..
        } = self;
        let explicit_family = (style.font_family != FontFamilyId::DEFAULT_SANS).then(|| {
            family_lists
                .entry(style.font_family)
                .or_insert_with(|| parley_font_families(style.font_family))
                .as_slice()
        });
        let mut builder = layouts.ranged_builder(fonts, text, 1.0, true);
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
        if style.font_variant_numeric != FontVariantNumericFlags::NORMAL {
            let mut tags: Vec<&'static str> = Vec::new();
            let f = style.font_variant_numeric;
            if f.contains(FontVariantNumericFlags::ORDINAL) {
                tags.push("\"ordn\"");
            }
            if f.contains(FontVariantNumericFlags::SLASHED_ZERO) {
                tags.push("\"zero\"");
            }
            if f.contains(FontVariantNumericFlags::LINING_NUMS) {
                tags.push("\"lnum\"");
            }
            if f.contains(FontVariantNumericFlags::OLDSTYLE_NUMS) {
                tags.push("\"onum\"");
            }
            if f.contains(FontVariantNumericFlags::PROPORTIONAL_NUMS) {
                tags.push("\"pnum\"");
            }
            if f.contains(FontVariantNumericFlags::TABULAR_NUMS) {
                tags.push("\"tnum\"");
            }
            if f.contains(FontVariantNumericFlags::DIAGONAL_FRACTIONS) {
                tags.push("\"frac\"");
            }
            if f.contains(FontVariantNumericFlags::STACKED_FRACTIONS) {
                tags.push("\"afrc\"");
            }
            if !tags.is_empty() {
                builder.push_default(StyleProperty::FontFeatures(parley::FontFeatures::Source(
                    Cow::Owned(tags.join(", ")),
                )));
            }
        }
        builder.push_default(parley::LineHeight::FontSizeRelative(style.line_height));
        builder.push_default(StyleProperty::LetterSpacing(
            style.letter_spacing.resolve(style.size),
        ));
        builder.push_default(StyleProperty::WordBreak(parley_word_break(
            style.word_break,
        )));
        builder.push_default(StyleProperty::TextWrapMode(parley_wrap(style.text_wrap)));
        builder.push_default(StyleProperty::OverflowWrap(parley_overflow_wrap(
            style.overflow_wrap,
        )));
        builder.build(text)
    }

    /// 用当前样式断行一段文本；截断候选使用它，不进入缓存。
    fn break_text(&mut self, text: &str, width: f32, style: TextStyle) -> Layout<()> {
        let mut layout = self.build(text, style);
        layout.set_alignment(alignment(style.align), AlignmentOptions::default());
        layout.break_all_lines(Some(width));
        layout
    }

    fn metrics(&mut self, text: &str, style: TextStyle) -> (Layout<()>, ContentWidths) {
        let key = TextKey::new(text, style);
        if !self.metrics.contains_key(&key) {
            let layout = self.build(text, style);
            let content = layout.calculate_content_widths();
            if self.metrics.len() >= METRICS_LIMIT {
                self.metrics.clear();
            }
            self.metrics
                .insert(key.clone(), TextMetrics { layout, content });
        }
        let metrics = self.metrics.get(&key).expect("metrics were just inserted");
        (metrics.layout.clone(), metrics.content)
    }

    fn remember_shaped(&mut self, key: ShapedKey, shaped: &ShapedText) {
        if self.shaped.len() >= SHAPED_LIMIT {
            self.shaped.clear();
        }
        self.shaped.insert(key, shaped.clone());
    }

    /// 按宽度断行并应用行数限制；返回与 caret/selection 共用的显示映射。
    pub(crate) fn shape(&mut self, text: &str, max_width: f32, style: TextStyle) -> ShapedText {
        let width = max_width.max(0.0);
        let key = ShapedKey {
            text: TextKey::new(text, style),
            width_bits: width.to_bits(),
        };
        if let Some(shaped) = self.shaped.get(&key) {
            return shaped.clone();
        }
        let shaped = self.clamp_shape(text, width, style);
        self.remember_shaped(key, &shaped);
        shaped
    }

    /// 断行完整文本；超出上限时只保留可见前缀，并按需要追加省略号。
    ///
    /// 候选前缀在最后一条可见行内二分查找：省略号本身按实际字体宽度测量，
    /// 因此最后一行永远不超过可用宽度。找不到任何可显示的前缀时保留上一行
    /// 之前的内容；可见字符数从映射中如实报告，隐藏字符不会产生幻影 caret。
    fn clamp_shape(&mut self, text: &str, width: f32, style: TextStyle) -> ShapedText {
        let source = text.chars().count();
        let Some(max_lines) = style.line_limit() else {
            let layout = self.break_text(text, width, style);
            return ShapedText::whole(layout, text);
        };
        let layout = self.break_text(text, width, style);
        if layout.len() <= max_lines && layout.width() <= width + WIDTH_EPSILON {
            return ShapedText::whole(layout, text);
        }
        let last = layout.get(max_lines - 1);
        let line_start = last.map_or(0, |line| line.text_range().start);
        let line_end = last.map_or(text.len(), |line| line.text_range().end);
        let suffix = style.ellipsis();
        let mut boundaries: Vec<usize> = text[line_start..line_end]
            .char_indices()
            .map(|(offset, _)| line_start + offset)
            .collect();
        boundaries.push(line_end);
        let mut best: Option<(usize, String, Layout<()>)> = None;
        let mut low = 0;
        let mut high = boundaries.len();
        while low < high {
            let middle = (low + high) / 2;
            let end = boundaries[middle];
            let mut candidate = String::with_capacity(end + suffix.len());
            candidate.push_str(&text[..end]);
            candidate.push_str(suffix);
            let candidate_layout = self.break_text(&candidate, width, style);
            if fits(&candidate_layout, width, max_lines) {
                best = Some((end, candidate, candidate_layout));
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if let Some((end, shaped_text, layout)) = best {
            let visible = text[..end].chars().count();
            return ShapedText::truncated(layout, shaped_text, source, visible);
        }
        // 省略号连一行都放不下：保留上一条完整行之前的内容，不追加收尾。
        let fallback = self.break_text(&text[..line_start], width, style);
        let visible = text[..line_start].chars().count();
        ShapedText::truncated(fallback, text[..line_start].to_owned(), source, visible)
    }

    /// 供 Taffy leaf 测量使用；返回边框盒尺寸与首行 baseline。
    pub(crate) fn measure(
        &mut self,
        text: &str,
        dimensions: TaffySize<Option<f32>>,
        available: TaffySize<AvailableSpace>,
        style: TextStyle,
    ) -> (TaffySize<f32>, f32) {
        let key = MeasureKey {
            text: TextKey::new(text, style),
            width_bits: dimensions.width.map(f32::to_bits),
            available: AvailableKey::new(available.width),
        };
        if let Some(result) = self.measured.get(&key) {
            return (result.size, result.baseline);
        }
        let (_, content) = self.metrics(text, style);
        let width = match available.width {
            AvailableSpace::MinContent => content.min,
            AvailableSpace::MaxContent => content.max,
            AvailableSpace::Definite(available_width) => {
                dimensions.width.unwrap_or(available_width)
            }
        };
        // 断行与截断只接受一次；测量与发射共用同一份显示映射。
        let shaped = self.shape(text, width, style);
        let layout = shaped.layout();
        let intrinsic_width = match available.width {
            AvailableSpace::MinContent => content.min,
            AvailableSpace::MaxContent => content.max,
            AvailableSpace::Definite(width) if dimensions.width.is_none() => {
                layout.width().max(content.min.min(width))
            }
            AvailableSpace::Definite(_) => layout.width(),
        };
        // Taffy 把最终布局尺寸取整到整像素；向上取整测量结果，避免下一轮
        // 以少一个像素的宽度重新断行。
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
        if self.measured.len() >= MEASURE_LIMIT {
            self.measured.clear();
        }
        self.measured.insert(key, result);
        (result.size, result.baseline)
    }
}

/// 断行结果的容差：Parley 的 advance 是 `f32`，同一行可能在末位抖动。
const WIDTH_EPSILON: f32 = 0.01;
/// 合成斜体/倾斜倾角上限（度）：`±90°` 在 `f32` 下 `tan(90°)` 溢出为负值且斜切矩阵奇异，
/// 在整形产出、包围盒外扩与字形绘制三处共享同一有限上界以保证一致且无奇异变换。
pub(crate) const MAX_SYNTHETIC_OBLIQUE_DEG: f32 = 85.0;

fn fits(layout: &Layout<()>, width: f32, max_lines: usize) -> bool {
    layout.len() <= max_lines && layout.width() <= width + WIDTH_EPSILON
}

/// 把已断行的显示文本转换成绝对坐标的 glyph run。
pub(crate) fn runs(shaped: &ShapedText, origin: Point) -> Vec<TextRun> {
    let mut runs = Vec::new();
    for line in shaped.layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let raw_skew = run.synthesis().skew().unwrap_or(0.0);
            let skew_degrees = if raw_skew.is_finite() {
                raw_skew.clamp(-MAX_SYNTHETIC_OBLIQUE_DEG, MAX_SYNTHETIC_OBLIQUE_DEG)
            } else {
                0.0
            };
            runs.push(TextRun::new(
                run.font().clone(),
                run.font_size(),
                run.normalized_coords()
                    .iter()
                    .map(|coord| coord.to_bits())
                    .collect(),
                origin.y + glyph_run.baseline(),
                glyph_run
                    .positioned_glyphs()
                    .map(|glyph| PositionedGlyph {
                        id: glyph.id,
                        x: origin.x + glyph.x,
                        y: origin.y + glyph.y,
                        advance: glyph.advance,
                    })
                    .collect(),
                skew_degrees,
                run.font_metrics().underline_size,
            ));
        }
    }
    runs
}

fn caret_at_byte(layout: &Layout<()>, origin: Point, byte: usize) -> Rect {
    let geometry =
        Cursor::from_byte_index(layout, byte, Affinity::Downstream).geometry(layout, 1.0);
    let rect = to_rect(geometry, origin);
    if rect.width > 0.0 && rect.height > 0.0 {
        rect
    } else {
        fallback_caret(layout, origin)
    }
}

fn byte_of_char(text: &str, char_offset: usize) -> usize {
    text.char_indices()
        .nth(char_offset)
        .map_or(text.len(), |(byte, _)| byte)
}

fn to_rect(geometry: parley::BoundingBox, origin: Point) -> Rect {
    Rect::new(
        origin.x + geometry.x0 as f32,
        origin.y + geometry.y0 as f32,
        (geometry.x1 - geometry.x0) as f32,
        (geometry.y1 - geometry.y0) as f32,
    )
}

/// 空段落可能没有可用于几何的 cluster；用首行行高给出一个可见 caret。
fn fallback_caret(layout: &Layout<()>, origin: Point) -> Rect {
    let height = layout
        .lines()
        .next()
        .map_or(FONT_SIZE * LINE_HEIGHT, |line| line.metrics().line_height);
    Rect::new(origin.x, origin.y, 1.0, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG_LATIN: &str = "the quick brown fox jumps over the lazy dog";

    fn truncate_style() -> TextStyle {
        TextStyle {
            text_wrap: TextWrapMode::NoWrap,
            text_overflow: TextOverflow::Ellipsis,
            ..TextStyle::DEFAULT
        }
    }

    fn clamp_style(lines: u16) -> TextStyle {
        TextStyle {
            line_clamp: Some(lines),
            text_overflow: TextOverflow::Ellipsis,
            ..TextStyle::DEFAULT
        }
    }

    #[test]
    fn measured_widths_land_on_the_pixel_grid() {
        let mut shaper = TextShaper::new();
        let layout = shaper.build("Load sample", TextStyle::DEFAULT);
        let max_content = layout.calculate_content_widths().max;
        assert!(
            max_content.fract() != 0.0,
            "the fixture has a fractional width"
        );

        let (size, _) = shaper.measure(
            "Load sample",
            TaffySize {
                width: None,
                height: None,
            },
            TaffySize {
                width: AvailableSpace::MaxContent,
                height: AvailableSpace::MaxContent,
            },
            TextStyle::DEFAULT,
        );
        assert_eq!(size.width, max_content.ceil());
        assert!(
            size.width >= max_content,
            "the measured width never rounds below the line"
        );
    }

    #[test]
    fn shaped_layouts_are_reused_only_for_identical_layout_inputs() {
        let mut shaper = TextShaper::new();
        let first = shaper.shape("hello", 100.0, TextStyle::DEFAULT);
        assert_eq!(shaper.shaped.len(), 1);
        let cached = shaper.shape("hello", 100.0, TextStyle::DEFAULT);
        assert_eq!(shaper.shaped.len(), 1, "an identical shape is a cache hit");
        assert_eq!(
            (first.layout().width(), first.layout().height()),
            (cached.layout().width(), cached.layout().height())
        );

        shaper.shape("hello", 90.0, TextStyle::DEFAULT);
        assert_eq!(shaper.shaped.len(), 2, "a different width is a new entry");
        shaper.shape(
            "hello",
            100.0,
            TextStyle {
                size: 18.0,
                ..TextStyle::DEFAULT
            },
        );
        assert_eq!(shaper.shaped.len(), 3, "a different style is a new entry");

        // 新增排版属性都进入缓存身份：装饰、字距、断行、换行、行数限制与字体族。
        for (index, style) in [
            TextStyle {
                decoration: TextDecoration::Underline,
                ..TextStyle::DEFAULT
            },
            TextStyle {
                letter_spacing: StyleLetterSpacing::from_fixed(2),
                ..TextStyle::DEFAULT
            },
            TextStyle {
                word_break: WordBreak::BreakAll,
                ..TextStyle::DEFAULT
            },
            TextStyle {
                text_wrap: TextWrapMode::NoWrap,
                ..TextStyle::DEFAULT
            },
            TextStyle {
                line_clamp: Some(2),
                ..TextStyle::DEFAULT
            },
            TextStyle {
                font_family: FontFamilyId::try_intern("monospace").expect("mono"),
                ..TextStyle::DEFAULT
            },
        ]
        .into_iter()
        .enumerate()
        {
            shaper.shape("hello", 100.0, style);
            assert_eq!(
                shaper.shaped.len(),
                4 + index,
                "a distinct layout input is a new entry"
            );
        }
    }

    #[test]
    fn repeated_measurements_reuse_the_cached_result() {
        let mut shaper = TextShaper::new();
        let dimensions = TaffySize {
            width: Some(180.0),
            height: None,
        };
        let available = TaffySize {
            width: AvailableSpace::Definite(180.0),
            height: AvailableSpace::MaxContent,
        };
        let first = shaper.measure("hello world", dimensions, available, TextStyle::DEFAULT);
        assert_eq!(shaper.measured.len(), 1);
        let second = shaper.measure("hello world", dimensions, available, TextStyle::DEFAULT);
        assert_eq!(
            shaper.measured.len(),
            1,
            "an identical measure is a cache hit"
        );
        assert_eq!(first, second);

        let wider = TaffySize {
            width: AvailableSpace::Definite(240.0),
            height: AvailableSpace::MaxContent,
        };
        shaper.measure("hello world", dimensions, wider, TextStyle::DEFAULT);
        assert_eq!(shaper.measured.len(), 2, "a different width is a new entry");
    }

    #[test]
    fn a_non_collapsed_selection_produces_ordered_rects() {
        let mut shaper = TextShaper::new();
        let shaped = shaper.shape("hello world", 200.0, TextStyle::DEFAULT);
        let origin = Point::new(10.0, 20.0);
        let rects = shaped.selection(origin, CharRange::new(1, 4));
        assert!(!rects.is_empty(), "a selection has geometry");
        assert!(
            rects
                .iter()
                .all(|rect| rect.width > 0.0 && rect.height > 0.0)
        );
        let caret = shaped.caret(origin, 1);
        assert!(rects[0].x >= caret.x, "selection starts at its first char");

        let reversed = shaped.selection(origin, CharRange::new(4, 1));
        assert_eq!(rects, reversed, "the range is normalized");
        assert!(
            shaped.selection(origin, CharRange::new(2, 2)).is_empty(),
            "a collapsed selection has no highlight"
        );
    }

    #[test]
    fn single_line_truncation_fits_the_measured_ellipsis_and_folds_hidden_carets() {
        let mut shaper = TextShaper::new();
        let style = truncate_style();
        let origin = Point::new(5.0, 15.0);
        let shaped = shaper.shape(LONG_LATIN, 70.0, style);
        assert!(shaped.is_truncated(), "the fixture overflows the width");
        assert_eq!(shaped.source_chars(), LONG_LATIN.chars().count());
        assert!(
            shaped.visible_chars() < shaped.source_chars(),
            "some characters are hidden"
        );
        assert_eq!(shaped.layout().len(), 1, "truncate keeps a single line");
        assert!(
            shaped.layout().width() <= 70.0 + WIDTH_EPSILON,
            "the visible prefix plus ellipsis fits the measured width"
        );
        assert!(shaped.shaped_text.ends_with('\u{2026}'));

        // 隐藏字符没有幻影位置：它们都折叠到可见前缀末尾。
        let boundary = shaped.visible_chars();
        let visible_caret = shaped.caret(origin, boundary);
        let hidden_caret = shaped.caret(origin, shaped.source_chars());
        assert_eq!(visible_caret, hidden_caret);
        assert!(
            shaped
                .selection(origin, CharRange::new(boundary + 1, shaped.source_chars()))
                .is_empty(),
            "a fully hidden selection has no geometry"
        );
        let visible_selection = shaped.selection(origin, CharRange::new(1, boundary));
        assert!(!visible_selection.is_empty());
        assert!(visible_selection.iter().all(|rect| rect.right() <= 75.0));

        // caret stops 与源文本一一对应，折叠后的重复位置稳定。
        let stops = shaped.caret_stops(origin);
        assert_eq!(stops.len(), shaped.source_chars() + 1);
        assert_eq!(stops[boundary].1, stops[shaped.source_chars()].1);
    }

    #[test]
    fn line_clamp_keeps_the_requested_line_count_for_one_two_and_many() {
        let mut shaper = TextShaper::new();
        let mut heights = Vec::new();
        for lines in [1_u16, 2, 3] {
            let shaped = shaper.shape(LONG_LATIN, 90.0, clamp_style(lines));
            assert!(shaped.is_truncated());
            assert!(
                shaped.layout().len() <= usize::from(lines),
                "{lines} lines are kept"
            );
            assert!(
                shaped.layout().width() <= 90.0 + WIDTH_EPSILON,
                "the last clamped line fits"
            );
            assert!(shaped.shaped_text.ends_with('\u{2026}'));
            heights.push(shaped.layout().height());
        }
        assert!(
            heights[0] < heights[1] && heights[1] < heights[2],
            "more clamped lines are taller: {heights:?}"
        );
    }

    #[test]
    fn clamping_without_ellipsis_drops_lines_instead_of_appending_one() {
        let mut shaper = TextShaper::new();
        let style = TextStyle {
            line_clamp: Some(2),
            text_overflow: TextOverflow::Clip,
            ..TextStyle::DEFAULT
        };
        let shaped = shaper.shape(LONG_LATIN, 90.0, style);
        assert!(shaped.is_truncated());
        assert!(!shaped.shaped_text.contains('\u{2026}'));
        assert!(shaped.layout().len() <= 2);
        assert!(shaped.visible_chars() < shaped.source_chars());
    }

    #[test]
    fn text_that_fits_is_not_marked_truncated() {
        let mut shaper = TextShaper::new();
        let shaped = shaper.shape("hello", 200.0, clamp_style(2));
        assert!(!shaped.is_truncated());
        assert_eq!(shaped.visible_chars(), shaped.source_chars());
        assert!(shaped.caret_stops(Point::ZERO).len() == shaped.source_chars() + 1);
    }

    #[test]
    fn letter_spacing_widens_the_same_text() {
        let mut shaper = TextShaper::new();
        let base = shaper.shape("hello world", 1000.0, TextStyle::DEFAULT);
        let wide = shaper.shape(
            "hello world",
            1000.0,
            TextStyle {
                letter_spacing: StyleLetterSpacing::from_fixed(8),
                ..TextStyle::DEFAULT
            },
        );
        assert!(wide.layout().width() > base.layout().width());
        let tight = shaper.shape(
            "hello world",
            1000.0,
            TextStyle {
                letter_spacing: StyleLetterSpacing::from_fixed(-8),
                ..TextStyle::DEFAULT
            },
        );
        assert!(tight.layout().width() < base.layout().width());
    }

    #[test]
    fn latin_words_wrap_only_when_break_rules_allow_it() {
        let mut shaper = TextShaper::new();
        let word = "abcdefghijklmnopqrstuvwxyz";
        let normal = shaper.shape(word, 40.0, TextStyle::DEFAULT);
        assert_eq!(
            normal.layout().len(),
            1,
            "a long word stays on one line by default"
        );
        let broken = shaper.shape(
            word,
            40.0,
            TextStyle {
                word_break: WordBreak::BreakAll,
                ..TextStyle::DEFAULT
            },
        );
        assert!(broken.layout().len() > 1, "break-all splits the word");
        let emergency = shaper.shape(
            word,
            40.0,
            TextStyle {
                overflow_wrap: OverflowWrap::BreakWord,
                ..TextStyle::DEFAULT
            },
        );
        assert!(
            emergency.layout().len() > 1,
            "break-words splits an unbreakable word"
        );
    }

    #[test]
    fn cjk_words_keep_together_only_under_keep_all() {
        let mut shaper = TextShaper::new();
        let text = "你好世界你好世界";
        let normal = shaper.shape(text, 30.0, TextStyle::DEFAULT);
        assert!(normal.layout().len() > 1, "CJK text breaks by default");
        let kept = shaper.shape(
            text,
            30.0,
            TextStyle {
                word_break: WordBreak::KeepAll,
                ..TextStyle::DEFAULT
            },
        );
        assert_eq!(
            kept.layout().len(),
            1,
            "keep-all forbids breaks inside the CJK run"
        );
    }

    #[test]
    fn wrapping_can_be_disabled_without_ellipsis() {
        let mut shaper = TextShaper::new();
        let shaped = shaper.shape(
            LONG_LATIN,
            60.0,
            TextStyle {
                text_wrap: TextWrapMode::NoWrap,
                ..TextStyle::DEFAULT
            },
        );
        assert_eq!(shaped.layout().len(), 1);
        assert!(
            !shaped.is_truncated(),
            "clip is the default overflow policy"
        );
    }

    #[test]
    fn rtl_truncation_keeps_carets_inside_the_measured_line() {
        let mut shaper = TextShaper::new();
        let text = "שלום עולם שלום עולם";
        let shaped = shaper.shape(text, 60.0, truncate_style());
        assert!(shaped.is_truncated());
        assert_eq!(shaped.layout().len(), 1);
        assert!(shaped.layout().width() <= 60.0 + WIDTH_EPSILON);
        let origin = Point::new(0.0, 0.0);
        for (_, caret) in shaped.caret_stops(origin) {
            assert!(caret.x >= -WIDTH_EPSILON && caret.right() <= 60.0 + 1.0);
            assert!(caret.y.is_finite() && caret.height > 0.0);
        }
        let boundary = shaped.visible_chars();
        assert_eq!(
            shaped.caret(origin, boundary),
            shaped.caret(origin, shaped.source_chars())
        );
    }

    #[test]
    fn line_geometry_reports_one_extent_per_visible_line() {
        let mut shaper = TextShaper::new();
        let shaped = shaper.shape(LONG_LATIN, 90.0, clamp_style(2));
        let origin = Point::new(3.0, 7.0);
        let lines = line_geometry(shaped.layout(), origin);
        assert_eq!(lines.len(), shaped.layout().len());
        let mut previous = f32::MIN;
        for line in &lines {
            assert!(line.left < line.right);
            assert!(line.baseline > previous, "baselines advance down the block");
            previous = line.baseline;
        }
    }

    #[test]
    fn hard_breaks_count_towards_the_clamp() {
        let mut shaper = TextShaper::new();
        let text = "alpha\nbravo\ncharlie\ndelta";
        let shaped = shaper.shape(text, 200.0, clamp_style(2));
        assert!(shaped.is_truncated());
        assert!(shaped.layout().len() <= 2);
        assert!(shaped.shaped_text.ends_with('\u{2026}'));
        assert!(shaped.visible_chars() < shaped.source_chars());
        let stops = shaped.caret_stops(Point::ZERO);
        assert_eq!(stops.len(), shaped.source_chars() + 1);
        assert_eq!(
            stops[shaped.visible_chars()].1,
            stops[shaped.source_chars()].1
        );
    }

    #[test]
    fn empty_and_fitting_text_are_never_truncated() {
        let mut shaper = TextShaper::new();
        let empty = shaper.shape("", 0.0, truncate_style());
        assert!(!empty.is_truncated());
        assert_eq!(empty.visible_chars(), 0);
        assert_eq!(empty.caret_stops(Point::ZERO).len(), 1);

        let short = shaper.shape("short", 200.0, truncate_style());
        assert!(!short.is_truncated());
        assert_eq!(short.visible_chars(), short.source_chars());
    }

    #[test]
    fn a_zero_width_clamp_hides_everything_without_panicking() {
        let mut shaper = TextShaper::new();
        let shaped = shaper.shape(LONG_LATIN, 0.0, truncate_style());
        assert_eq!(shaped.visible_chars(), 0);
        assert!(shaped.layout().width() <= WIDTH_EPSILON);
        let origin = Point::new(0.0, 0.0);
        assert_eq!(
            shaped.caret(origin, 0),
            shaped.caret(origin, shaped.source_chars())
        );
    }
}

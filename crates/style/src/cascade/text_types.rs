//! S08 文本排版扩展的紧凑驻留句柄与强类型枚举。
//!
//! 所有句柄均实现 `Copy + Eq + Hash`，使 `ComputedStyle::text` 与渲染侧 `TextStyle`
//! 保持零堆拷贝的纯值语义；全局驻留表按确定性容量与字节上限封顶，防止动态输入无界增长。

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, OnceLock, PoisonError};

use super::property::InternCapacityError;

/// `text-overflow: "<string>"` 驻留表容量上限。
pub const MAX_INTERNED_TEXT_OVERFLOW_STRINGS: usize = 4_096;

/// 单条 `text-overflow: "<string>"` 的最大字节数。
pub const MAX_INTERNED_TEXT_OVERFLOW_BYTES: usize = 1_024;

/// `font-feature-settings` / `font-variation-settings` 驻留表容量上限。
pub const MAX_INTERNED_FONT_SETTINGS: usize = 4_096;

/// 单条 `font-feature-settings` / `font-variation-settings` 列表的最大条目数。
pub const MAX_INTERNED_FONT_SETTINGS_ENTRIES: usize = 128;

/// `text-indent` 关键字标志位（`hanging` / `each-line`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextIndentFlags(u8);

impl TextIndentFlags {
    /// 无附加关键字（仅缩进首行）。
    pub const NONE: Self = Self(0);
    /// `hanging`：反转为缩进非首行。
    pub const HANGING: Self = Self(1 << 0);
    /// `each-line`：每次强制换行后的行同样缩进。
    pub const EACH_LINE: Self = Self(1 << 1);

    /// 由布尔标志构造。
    #[must_use]
    pub const fn from_flags(hanging: bool, each_line: bool) -> Self {
        let mut bits = 0_u8;
        if hanging {
            bits |= Self::HANGING.0;
        }
        if each_line {
            bits |= Self::EACH_LINE.0;
        }
        Self(bits)
    }

    /// 是否未设置任何标志位。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 是否包含 `hanging`。
    #[must_use]
    pub const fn hanging(self) -> bool {
        (self.0 & Self::HANGING.0) != 0
    }

    /// 是否包含 `each-line`。
    #[must_use]
    pub const fn each_line(self) -> bool {
        (self.0 & Self::EACH_LINE.0) != 0
    }
}

/// `text-transform` 计算值（覆盖 CSS Text 3/4 全量 6 个关键字）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextTransformVal {
    /// `none`
    #[default]
    None,
    /// `uppercase`
    Uppercase,
    /// `lowercase`
    Lowercase,
    /// `capitalize`
    Capitalize,
    /// `full-width`
    FullWidth,
    /// `full-size-kana`
    FullSizeKana,
}

impl TextTransformVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Uppercase => "uppercase",
            Self::Lowercase => "lowercase",
            Self::Capitalize => "capitalize",
            Self::FullWidth => "full-width",
            Self::FullSizeKana => "full-size-kana",
        }
    }
}

/// 驻留的自定义 `text-overflow: "<string>"` 句柄（`Copy + Eq + Hash`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextOverflowStringId(u16);

impl TextOverflowStringId {
    /// 空串槽位（固定为 0）。
    pub const EMPTY: Self = Self(0);

    /// 驻留一条自定义截断字符串；超出容量或字节上限时返回 [`InternCapacityError`]。
    pub fn try_intern(text: &str) -> Result<Self, InternCapacityError> {
        if text.is_empty() {
            return Ok(Self::EMPTY);
        }
        if text.len() > MAX_INTERNED_TEXT_OVERFLOW_BYTES {
            return Err(InternCapacityError);
        }
        let mut table = text_overflow_table();
        if let Some(&id) = table.by_text.get(text) {
            return Ok(Self(id));
        }
        if table.texts.len() >= MAX_INTERNED_TEXT_OVERFLOW_STRINGS {
            return Err(InternCapacityError);
        }
        let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
        let id = table.texts.len() as u16;
        table.texts.push(leaked);
        table.by_text.insert(leaked, id);
        Ok(Self(id))
    }

    /// 取回驻留的自定义截断字符串。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        if self.0 == 0 {
            return "";
        }
        let table = text_overflow_table();
        table.texts.get(usize::from(self.0)).copied().unwrap_or("")
    }
}

impl Default for TextOverflowStringId {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl fmt::Debug for TextOverflowStringId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TextOverflowStringId({:?})", self.as_str())
    }
}

struct TextOverflowTable {
    by_text: HashMap<&'static str, u16>,
    texts: Vec<&'static str>,
}

static TEXT_OVERFLOW_STRINGS: OnceLock<Mutex<TextOverflowTable>> = OnceLock::new();

fn text_overflow_table() -> std::sync::MutexGuard<'static, TextOverflowTable> {
    TEXT_OVERFLOW_STRINGS
        .get_or_init(|| {
            Mutex::new(TextOverflowTable {
                by_text: HashMap::from([("", 0)]),
                texts: vec![""],
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// `text-overflow` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextOverflowVal {
    /// `clip`
    #[default]
    Clip,
    /// `ellipsis`
    Ellipsis,
    /// 自定义截断串（`text-overflow: "<string>"`）。
    Custom(TextOverflowStringId),
}

impl TextOverflowVal {
    /// 返回关键字文本；自定义串返回 `None`（CSSOM 序列化使用引号转义形式）。
    #[must_use]
    pub const fn as_keyword_str(self) -> Option<&'static str> {
        match self {
            Self::Clip => Some("clip"),
            Self::Ellipsis => Some("ellipsis"),
            Self::Custom(_) => None,
        }
    }

    /// 返回标准 CSS 序列化文本（关键字或双引号转义字面量）。
    #[must_use]
    pub fn to_css_string(self) -> String {
        match self {
            Self::Clip => "clip".to_owned(),
            Self::Ellipsis => "ellipsis".to_owned(),
            Self::Custom(id) => super::resolve_custom::escape_css_string_literal(id.as_str()),
        }
    }
}

/// 单条已解析的 OpenType 特性设置（来自 `font-feature-settings`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpenTypeFeature {
    /// 4 字节 ASCII OpenType 特性标签（如 `*b"liga"`、`*b"ss01"`）。
    pub tag: [u8; 4],
    /// 非负整数开关/索引值（`0` 关闭、`1` 开启、`>= 2` 选型索引）。
    pub value: u32,
}

/// 驻留后的 `font-feature-settings` 结构化句柄（`Copy + Eq + Hash`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontFeatureSettingsId(u16);

impl FontFeatureSettingsId {
    /// `normal` 空列表槽位（固定为 0）。
    pub const NORMAL: Self = Self(0);

    /// 驻留按标签排序去重后的 OpenType 特性列表；超容量或条目超限时返回 [`InternCapacityError`]。
    pub fn try_intern(entries: &[OpenTypeFeature]) -> Result<Self, InternCapacityError> {
        if entries.is_empty() {
            return Ok(Self::NORMAL);
        }
        let css = format_features_css(entries);
        Self::try_intern_with_css(&css, entries)
    }

    pub(crate) fn try_intern_with_css(
        css: &str,
        entries: &[OpenTypeFeature],
    ) -> Result<Self, InternCapacityError> {
        if entries.is_empty() {
            return Ok(Self::NORMAL);
        }
        if entries.len() > MAX_INTERNED_FONT_SETTINGS_ENTRIES {
            return Err(InternCapacityError);
        }
        let mut table = font_feature_table();
        if let Some(&id) = table.by_slice.get(entries) {
            return Ok(Self(id));
        }
        if table.items.len() >= MAX_INTERNED_FONT_SETTINGS {
            return Err(InternCapacityError);
        }
        let leaked: &'static [OpenTypeFeature] = Box::leak(entries.to_vec().into_boxed_slice());
        let leaked_css: &'static str = Box::leak(css.to_owned().into_boxed_str());
        let id = table.items.len() as u16;
        table.items.push(leaked);
        table.css.push(leaked_css);
        table.by_slice.insert(leaked, id);
        Ok(Self(id))
    }

    /// 取回驻留的 OpenType 特性切片（`NORMAL` 返回空切片）。
    #[must_use]
    pub fn entries(self) -> &'static [OpenTypeFeature] {
        if self.0 == 0 {
            return &[];
        }
        let table = font_feature_table();
        table.items.get(usize::from(self.0)).copied().unwrap_or(&[])
    }

    /// 取回规范化 CSS 文本（`NORMAL` 返回 `None`）。
    #[must_use]
    pub fn as_str(self) -> Option<&'static str> {
        if self.0 == 0 {
            return None;
        }
        let table = font_feature_table();
        table.css.get(usize::from(self.0)).copied()
    }
}

fn format_features_css(entries: &[OpenTypeFeature]) -> String {
    let mut parts = Vec::with_capacity(entries.len());
    for feat in entries {
        let tag_str = std::str::from_utf8(&feat.tag).unwrap_or("    ");
        let quoted = super::resolve_custom::escape_css_string_literal(tag_str);
        if feat.value == 1 {
            parts.push(quoted);
        } else {
            parts.push(format!("{quoted} {}", feat.value));
        }
    }
    parts.join(", ")
}

impl Default for FontFeatureSettingsId {
    fn default() -> Self {
        Self::NORMAL
    }
}

impl fmt::Debug for FontFeatureSettingsId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FontFeatureSettingsId({:?})", self.entries())
    }
}

struct FontFeatureTable {
    by_slice: HashMap<&'static [OpenTypeFeature], u16>,
    items: Vec<&'static [OpenTypeFeature]>,
    css: Vec<&'static str>,
}

static FONT_FEATURES: OnceLock<Mutex<FontFeatureTable>> = OnceLock::new();

fn font_feature_table() -> std::sync::MutexGuard<'static, FontFeatureTable> {
    FONT_FEATURES
        .get_or_init(|| {
            Mutex::new(FontFeatureTable {
                by_slice: HashMap::from([(&[][..], 0)]),
                items: vec![&[]],
                css: vec!["normal"],
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// 单条已解析的可变字体轴设置（来自 `font-variation-settings`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpenTypeVariation {
    /// 4 字节 ASCII OpenType 变体轴标签（如 `*b"wght"`、`*b"opsz"`）。
    pub tag: [u8; 4],
    /// 规范化 `f32` 轴值的位表示（`-0.0` 已归一化为 `+0.0`，满足确定性 `Eq + Hash`）。
    pub value_bits: u32,
}

impl OpenTypeVariation {
    /// 从标签与 `f32` 轴值构造（归一化 `-0.0`）。
    #[must_use]
    pub fn new(tag: [u8; 4], value: f32) -> Self {
        let normalized = if value == 0.0 { 0.0_f32 } else { value };
        Self {
            tag,
            value_bits: normalized.to_bits(),
        }
    }

    /// 读取浮点轴值。
    #[must_use]
    pub fn value(self) -> f32 {
        f32::from_bits(self.value_bits)
    }
}

/// 驻留后的 `font-variation-settings` 结构化句柄（`Copy + Eq + Hash`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontVariationSettingsId(u16);

impl FontVariationSettingsId {
    /// `normal` 空列表槽位（固定为 0）。
    pub const NORMAL: Self = Self(0);

    /// 驻留按标签排序去重后的可变字体轴列表；超容量或条目超限时返回 [`InternCapacityError`]。
    pub fn try_intern(entries: &[OpenTypeVariation]) -> Result<Self, InternCapacityError> {
        if entries.is_empty() {
            return Ok(Self::NORMAL);
        }
        let css = format_variations_css(entries);
        Self::try_intern_with_css(&css, entries)
    }

    pub(crate) fn try_intern_with_css(
        css: &str,
        entries: &[OpenTypeVariation],
    ) -> Result<Self, InternCapacityError> {
        if entries.is_empty() {
            return Ok(Self::NORMAL);
        }
        if entries.len() > MAX_INTERNED_FONT_SETTINGS_ENTRIES {
            return Err(InternCapacityError);
        }
        let mut table = font_variation_table();
        if let Some(&id) = table.by_key.get(&(css, entries)) {
            return Ok(Self(id));
        }
        if table.items.len() >= MAX_INTERNED_FONT_SETTINGS {
            return Err(InternCapacityError);
        }
        let leaked: &'static [OpenTypeVariation] = Box::leak(entries.to_vec().into_boxed_slice());
        let leaked_css: &'static str = Box::leak(css.to_owned().into_boxed_str());
        let id = table.items.len() as u16;
        table.items.push(leaked);
        table.css.push(leaked_css);
        table.by_key.insert((leaked_css, leaked), id);
        Ok(Self(id))
    }

    /// 取回驻留的可变字体轴切片（`NORMAL` 返回空切片）。
    #[must_use]
    pub fn entries(self) -> &'static [OpenTypeVariation] {
        if self.0 == 0 {
            return &[];
        }
        let table = font_variation_table();
        table.items.get(usize::from(self.0)).copied().unwrap_or(&[])
    }

    /// 取回规范化 CSS 文本（`NORMAL` 返回 `None`）。
    #[must_use]
    pub fn as_str(self) -> Option<&'static str> {
        if self.0 == 0 {
            return None;
        }
        let table = font_variation_table();
        table.css.get(usize::from(self.0)).copied()
    }
}

fn format_variations_css(entries: &[OpenTypeVariation]) -> String {
    let mut parts = Vec::with_capacity(entries.len());
    for var in entries {
        let tag_str = std::str::from_utf8(&var.tag).unwrap_or("    ");
        let quoted = super::resolve_custom::escape_css_string_literal(tag_str);
        let num = super::calc_eval::format_css_number(f64::from(var.value()));
        parts.push(format!("{quoted} {num}"));
    }
    parts.join(", ")
}

impl Default for FontVariationSettingsId {
    fn default() -> Self {
        Self::NORMAL
    }
}

impl fmt::Debug for FontVariationSettingsId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FontVariationSettingsId({:?})", self.entries())
    }
}

struct FontVariationTable {
    by_key: HashMap<(&'static str, &'static [OpenTypeVariation]), u16>,
    items: Vec<&'static [OpenTypeVariation]>,
    css: Vec<&'static str>,
}

static FONT_VARIATIONS: OnceLock<Mutex<FontVariationTable>> = OnceLock::new();

fn font_variation_table() -> std::sync::MutexGuard<'static, FontVariationTable> {
    FONT_VARIATIONS
        .get_or_init(|| {
            Mutex::new(FontVariationTable {
                by_key: HashMap::from([(("", &[][..]), 0)]),
                items: vec![&[]],
                css: vec!["normal"],
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

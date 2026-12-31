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

    /// 规范化（按标签 ASCII 升序、重复标签末项覆写）并驻留 OpenType 特性列表；
    /// 超容量或去重前条目数超限时返回 [`InternCapacityError`]。
    pub fn try_intern(entries: &[OpenTypeFeature]) -> Result<Self, InternCapacityError> {
        if entries.is_empty() {
            return Ok(Self::NORMAL);
        }
        if entries.len() > MAX_INTERNED_FONT_SETTINGS_ENTRIES {
            return Err(InternCapacityError);
        }
        let mut canonical: Vec<OpenTypeFeature> = Vec::with_capacity(entries.len());
        for &feat in entries {
            match canonical.binary_search_by_key(&feat.tag, |f| f.tag) {
                Ok(idx) => canonical[idx].value = feat.value,
                Err(idx) => canonical.insert(idx, feat),
            }
        }
        let css = format_features_css(&canonical);
        Self::try_intern_with_css(&css, &canonical)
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

    /// 规范化（按标签 ASCII 升序、重复标签末项覆写）并驻留可变字体轴列表；
    /// 超容量或去重前条目数超限时返回 [`InternCapacityError`]。
    pub fn try_intern(entries: &[OpenTypeVariation]) -> Result<Self, InternCapacityError> {
        if entries.is_empty() {
            return Ok(Self::NORMAL);
        }
        if entries.len() > MAX_INTERNED_FONT_SETTINGS_ENTRIES {
            return Err(InternCapacityError);
        }
        let mut canonical: Vec<OpenTypeVariation> = Vec::with_capacity(entries.len());
        for &var in entries {
            let norm = OpenTypeVariation::new(var.tag, var.value());
            match canonical.binary_search_by_key(&norm.tag, |v| v.tag) {
                Ok(idx) => canonical[idx] = norm,
                Err(idx) => canonical.insert(idx, norm),
            }
        }
        let css = format_variations_css(&canonical);
        Self::try_intern_with_css(&css, &canonical)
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

#[cfg(all(test, feature = "runtime-css"))]
mod tests {
    use super::*;
    use crate::cascade::{
        CapabilityMatrix, CompiledSheet, Environment, Facts, FontSmoothingVal, Inherited,
        NodeFacts, Resolve, StyleLayers, TextAlignVal,
    };

    #[test]
    fn s08_full_cascade_and_current_share_intern_limits_and_try_intern_canonicalizes() {
        let env = Environment::full_cascade();
        let env_cur = Environment::new();
        let node = || Facts::standalone(NodeFacts::new("div").with_attr("class", "a"));
        let resolve_fc = |css: &str| {
            let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
                .expect("full cascade parse");
            let layers = StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            };
            Resolve::resolve_layers_with_trace(&layers, &node(), &Inherited::default(), None, &env)
                .expect("over-limit value must not abort resolve with InternCapacity")
        };
        let resolve_cur = |css: &str| {
            let sheet =
                CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("current parse");
            let layers = StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            };
            Resolve::resolve_layers_with_trace(
                &layers,
                &node(),
                &Inherited::default(),
                None,
                &env_cur,
            )
            .expect("current resolve")
        };

        let long_ov = "x".repeat(MAX_INTERNED_TEXT_OVERFLOW_BYTES + 1);
        let css_ov = format!(".a {{ text-overflow: \"{long_ov}\"; }}");
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(&css_ov)
                .is_err()
        );
        let res_ov = resolve_fc(&css_ov);
        assert_eq!(res_ov.style.text.text_overflow, TextOverflowVal::Clip);

        // `@supports` in both profiles agrees on rejecting over-limit `text-overflow`.
        let sup_ov =
            format!("@supports (text-overflow: \"{long_ov}\") {{ .a {{ text-align: center; }} }}");
        let res_sup = resolve_fc(&sup_ov);
        assert_eq!(res_sup.style.text.text_align, TextAlignVal::Start);

        // `var()`-expanded over-limit values in `FULL_CASCADE` trigger IACVT without aborting `resolve`.
        let css_ov_var = format!(".a {{ --ov: \"{long_ov}\"; text-overflow: var(--ov); }}");
        let res_ov_var = resolve_fc(&css_ov_var);
        assert_eq!(res_ov_var.style.text.text_overflow, TextOverflowVal::Clip);

        let many_feats = (0..=MAX_INTERNED_FONT_SETTINGS_ENTRIES)
            .map(|i| format!("\"f{i:03}\" 1"))
            .collect::<Vec<_>>()
            .join(", ");
        let css_feat = format!(".a {{ font-feature-settings: {many_feats}; }}");
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(&css_feat)
                .is_err()
        );
        let res_feat = resolve_fc(&css_feat);
        assert_eq!(
            res_feat.style.text.font_features,
            FontFeatureSettingsId::NORMAL
        );

        let many_vars = (0..=MAX_INTERNED_FONT_SETTINGS_ENTRIES)
            .map(|i| format!("\"v{i:03}\" {i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let css_var_axis = format!(".a {{ font-variation-settings: {many_vars}; }}");
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(&css_var_axis)
                .is_err()
        );
        let res_var = resolve_fc(&css_var_axis);
        assert_eq!(
            res_var.style.text.font_variations,
            FontVariationSettingsId::NORMAL
        );

        let f_id = FontFeatureSettingsId::try_intern(&[
            OpenTypeFeature {
                tag: *b"tnum",
                value: 1,
            },
            OpenTypeFeature {
                tag: *b"liga",
                value: 1,
            },
            OpenTypeFeature {
                tag: *b"liga",
                value: 0,
            },
        ])
        .expect("canonical features");
        assert_eq!(
            f_id.entries(),
            &[
                OpenTypeFeature {
                    tag: *b"liga",
                    value: 0,
                },
                OpenTypeFeature {
                    tag: *b"tnum",
                    value: 1,
                },
            ]
        );
        let v_id = FontVariationSettingsId::try_intern(&[
            OpenTypeVariation::new(*b"wght", 400.0),
            OpenTypeVariation::new(*b"opsz", 16.0),
            OpenTypeVariation::new(*b"wght", 700.0),
        ])
        .expect("canonical variations");
        assert_eq!(
            v_id.entries(),
            &[
                OpenTypeVariation::new(*b"opsz", 16.0),
                OpenTypeVariation::new(*b"wght", 700.0),
            ]
        );

        // `var()` 展开超过 128 条重复标签时，在去重前同样触发 IACVT（`CURRENT` 与 `FULL_CASCADE` 一致）。
        let dup_feats = vec!["\"liga\" 1"; MAX_INTERNED_FONT_SETTINGS_ENTRIES + 1].join(", ");
        let dup_feat_css = format!(".a {{ --f: {dup_feats}; font-feature-settings: var(--f); }}");
        assert_eq!(
            resolve_fc(&dup_feat_css).style.text.font_features,
            FontFeatureSettingsId::NORMAL
        );
        assert_eq!(
            resolve_cur(&dup_feat_css).style.text.font_features,
            FontFeatureSettingsId::NORMAL
        );

        let dup_vars = vec!["\"wght\" 500"; MAX_INTERNED_FONT_SETTINGS_ENTRIES + 1].join(", ");
        let dup_var_css = format!(".a {{ --v: {dup_vars}; font-variation-settings: var(--v); }}");
        assert_eq!(
            resolve_fc(&dup_var_css).style.text.font_variations,
            FontVariationSettingsId::NORMAL
        );
        assert_eq!(
            resolve_cur(&dup_var_css).style.text.font_variations,
            FontVariationSettingsId::NORMAL
        );

        // `-webkit-font-smoothing: subpixel-antialiased` 在 `CURRENT` 与 `FULL_CASCADE` 下保持一致 CSSOM 序列化与继承。
        let sm_css = ".a { -webkit-font-smoothing: subpixel-antialiased; }";
        let sm_cur = resolve_cur(sm_css);
        let sm_fc = resolve_fc(sm_css);
        assert_eq!(
            sm_cur.style.text.font_smoothing,
            FontSmoothingVal::SubpixelAntialiased
        );
        assert_eq!(
            sm_fc.style.text.font_smoothing,
            FontSmoothingVal::SubpixelAntialiased
        );
        assert_eq!(
            sm_cur.style.text.font_smoothing.as_css_str(),
            "subpixel-antialiased"
        );
        let child_inherited = Inherited::from_parent(&sm_cur.style);
        assert_eq!(
            child_inherited.font_smoothing,
            FontSmoothingVal::SubpixelAntialiased
        );
    }
}

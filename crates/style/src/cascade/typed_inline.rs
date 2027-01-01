//! 强类型动态内联声明直构通道（零 CSS 字符串格式化与零词法解析热路径）。
//!
//! 供 `zenui-runtime` 的静态/响应式 `style:*`（[`Length`] / [`Color`] / [`Opacity`]）与窗口化 `For`
//! spacer 更新直接构造并按 [`CapabilityMatrix`] 单源门禁校验 [`InlineDecl`]，消除热路径上的
//! `to_css_value()` 字符串分配、`tokenize()` 与 `parse_inline_style()` 往返开销。

use zenui_css_ir::value::{ColorMixStop, ColorSpace, CssColor, CssValue, Unit};

use super::InlineDecl;
use super::capability::{CapabilityMatrix, CapabilityProfile, RuleTargetContext};
use super::capability_resolve::check_standard_decl_parts_for_current;
use super::decl_validate::is_valid_full_cascade_decl;
use super::property::{PropertyId, StandardProperty};
use super::sheet::SheetParseError;
#[cfg(feature = "runtime-css")]
use super::value::DeclInternError;
#[cfg(not(feature = "runtime-css"))]
use super::value::StagedBlobPoolEntry;
use super::value::{CompactColor, CompactUnit, Decl, F32Bits, Value};
use crate::{Color, Length, LengthUnit, Opacity};

fn length_to_css(value: Length) -> (Option<Value>, CssValue) {
    let scalar = f64::from(value.fixed()) / 64.0;
    let exact_bits = F32Bits::from_f64_exact(scalar);
    match value.unit() {
        LengthUnit::Points => (
            exact_bits.map(|bits| Value::Dimension(bits, CompactUnit::Px)),
            CssValue::Dimension {
                value: scalar,
                unit: Unit::Px,
            },
        ),
        LengthUnit::Em => (
            exact_bits.map(|bits| Value::Dimension(bits, CompactUnit::Em)),
            CssValue::Dimension {
                value: scalar,
                unit: Unit::Em,
            },
        ),
        LengthUnit::Percent => (
            exact_bits.map(Value::Percentage),
            CssValue::Percentage(scalar),
        ),
    }
}

/// 验证标准属性名：与 `parse_single_property_decls` 保持完全一致的空白/标识符门禁。
fn lookup_exact_standard_property(
    property: &str,
) -> Result<Option<StandardProperty>, SheetParseError> {
    if property.is_empty()
        || property.trim() != property
        || !property
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Ok(None);
    }
    if property.starts_with("--") {
        return Ok(None);
    }
    let lower = if property.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(property.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(property)
    };
    Ok(StandardProperty::from_css_name(lower.as_ref()))
}

fn finalize_standard_inline(
    std_prop: StandardProperty,
    inline_val: Value,
    css_val: &CssValue,
    raw_fallback: Option<&str>,
    matrix: CapabilityMatrix,
) -> Result<Vec<InlineDecl>, SheetParseError> {
    let is_full = matrix.profile() == CapabilityProfile::FullCascade;
    if is_full {
        if !is_valid_full_cascade_decl(std_prop, css_val, raw_fallback) {
            return Ok(Vec::new());
        }
        Ok(vec![InlineDecl::from_decoded_decl(
            Decl::new(PropertyId::Standard(std_prop), inline_val, false),
            false,
        )])
    } else {
        check_standard_decl_parts_for_current(
            std_prop,
            css_val,
            raw_fallback,
            RuleTargetContext::INLINE,
        )?;
        Ok(vec![InlineDecl::from_decoded_decl(
            Decl::new(PropertyId::Standard(std_prop), inline_val, false),
            true,
        )])
    }
}

/// 直接由强类型 [`Length`] 构造并校验单属性内联声明（零格式化/零解析快路径）。
///
/// 对标准 CSS 属性跳过 `to_css_value()` + `parse_inline_style()`，直接构造紧凑 [`Value`] 并走
/// `CapabilityMatrix` 单源门禁；对自定义属性（`--*`）与非 ASCII 转义属性名回落至
/// [`InlineDecl::parse_single_property`] 以保留自定义属性原文语意。
pub(crate) fn from_typed_length_inner(
    property: &str,
    value: Length,
    matrix: CapabilityMatrix,
) -> Result<Vec<InlineDecl>, SheetParseError> {
    let Some(std_prop) = lookup_exact_standard_property(property)? else {
        return InlineDecl::parse_single_property(property, &value.to_css_value(), matrix);
    };
    let (inline_val, css_val) = length_to_css(value);
    if let Some(inline_val) = inline_val {
        finalize_standard_inline(std_prop, inline_val, &css_val, None, matrix)
    } else {
        finalize_pooled_standard_inline(std_prop, css_val, None, matrix)
    }
}

/// 直接由强类型 [`Color`] 构造并校验单属性内联声明（零格式化/零解析快路径）。
///
/// - [`Color::Literal`] 直接编码为内联 [`CompactColor::Srgba`]（零字符串分配、零全局池锁）；
/// - [`Color::Token`] / [`Color::TokenAlpha`] 直接构造 `CssValue::Var` / `CssColor::ColorMix` AST
///   并经单源能力校验与两阶段池提交，跳过 CSS 词法器与值解析器；
/// - 自定义属性（`--*`）回落至 [`InlineDecl::parse_single_property`] 以保留自定义属性原文。
pub(crate) fn from_typed_color_inner(
    property: &str,
    value: Color,
    matrix: CapabilityMatrix,
) -> Result<Vec<InlineDecl>, SheetParseError> {
    let Some(std_prop) = lookup_exact_standard_property(property)? else {
        return InlineDecl::parse_single_property(property, &value.to_css_value(), matrix);
    };
    match value {
        Color::Literal(rgba) => {
            let inline_val = Value::Color(CompactColor::Srgba(rgba));
            let css_val = CssValue::Color(CssColor::Hex(rgba));
            finalize_standard_inline(std_prop, inline_val, &css_val, None, matrix)
        }
        Color::Token(token) => {
            let var_name = crate::theme::color_token_css_var(token);
            let css_val = CssValue::Var {
                name: var_name.to_owned(),
                fallback: None,
                fallback_raw: None,
            };
            let raw = format!("var({var_name})");
            finalize_pooled_standard_inline(std_prop, css_val, Some(raw), matrix)
        }
        Color::TokenAlpha(token, pct) => {
            let var_name = crate::theme::color_token_css_var(token);
            let pct_u8 = pct.min(100);
            let css_val = CssValue::Color(CssColor::ColorMix {
                space: ColorSpace::Srgb,
                hue_method: None,
                left: Box::new(ColorMixStop {
                    color: CssValue::Var {
                        name: var_name.to_owned(),
                        fallback: None,
                        fallback_raw: None,
                    },
                    percentage: Some(CssValue::Percentage(f64::from(pct_u8))),
                }),
                right: Box::new(ColorMixStop {
                    color: CssValue::Color(CssColor::Named {
                        name: "transparent",
                        rgba: [0, 0, 0, 0],
                        raw: None,
                    }),
                    percentage: None,
                }),
            });
            let raw = format!("color-mix(in srgb, var({var_name}) {pct_u8}%, transparent)");
            finalize_pooled_standard_inline(std_prop, css_val, Some(raw), matrix)
        }
    }
}

fn finalize_pooled_standard_inline(
    std_prop: StandardProperty,
    css_val: CssValue,
    raw: Option<String>,
    matrix: CapabilityMatrix,
) -> Result<Vec<InlineDecl>, SheetParseError> {
    let raw_ref = raw.as_deref();
    let is_full = matrix.profile() == CapabilityProfile::FullCascade;
    if is_full {
        if !is_valid_full_cascade_decl(std_prop, &css_val, raw_ref) {
            return Ok(Vec::new());
        }
    } else {
        check_standard_decl_parts_for_current(
            std_prop,
            &css_val,
            raw_ref,
            RuleTargetContext::INLINE,
        )?;
    }
    let checked = !is_full;
    #[cfg(feature = "runtime-css")]
    {
        let parsed = zenui_css_ir::parser::ParsedDeclaration {
            property: std_prop.css_name().to_owned(),
            raw_value: raw.unwrap_or_default(),
            value: css_val,
            important: false,
        };
        let prepared = match Decl::prepare_from_parsed(&parsed) {
            Ok(p) => p,
            Err(DeclInternError::UnknownProperty(_)) if is_full => return Ok(Vec::new()),
            Err(e) => return Err(SheetParseError::Intern(e)),
        };
        let (decls, _) = Decl::commit_prepared_batch(vec![prepared], &[])?;
        Ok(decls
            .into_iter()
            .map(|d| InlineDecl::from_decoded_decl(d, checked))
            .collect())
    }
    #[cfg(not(feature = "runtime-css"))]
    {
        let is_var = matches!(css_val, CssValue::Var { .. });
        let staged = StagedBlobPoolEntry::prepare_css(css_val, raw_ref)?;
        let (_, pool_ids, _) = Decl::commit_decoded_blob_tables(&[], vec![staged], &[])?;
        let val = if is_var {
            Value::Var(pool_ids[0])
        } else {
            Value::Complex(pool_ids[0])
        };
        Ok(vec![InlineDecl::from_decoded_decl(
            Decl::new(PropertyId::Standard(std_prop), val, false),
            checked,
        )])
    }
}

/// 直接由强类型 [`Opacity`] 构造并校验单属性内联声明（零格式化/零解析快路径）。
pub(crate) fn from_typed_opacity_inner(
    property: &str,
    value: Opacity,
    matrix: CapabilityMatrix,
) -> Result<Vec<InlineDecl>, SheetParseError> {
    let Some(std_prop) = lookup_exact_standard_property(property)? else {
        return InlineDecl::parse_single_property(property, &value.to_css_value(), matrix);
    };
    let scalar = f64::from(value.value()) / 100.0;
    let css_val = CssValue::Number(scalar);
    if super::value_helpers::is_integer_sensitive_property(std_prop)
        && !matches!(value.value(), 0 | 100)
    {
        return finalize_pooled_standard_inline(
            std_prop,
            css_val,
            Some(value.to_css_value()),
            matrix,
        );
    }
    if let Some(bits) = F32Bits::from_f64_exact(scalar) {
        // `z-index` / `order` / `grid-column` 等整数敏感属性需检查原始记号是否为整数（`0` / `1` 是整数，`0.5` 不是）。
        let raw_hint = match value.value() {
            0 => Some("0"),
            100 => Some("1"),
            _ => None,
        };
        finalize_standard_inline(std_prop, Value::Number(bits), &css_val, raw_hint, matrix)
    } else {
        finalize_pooled_standard_inline(std_prop, css_val, None, matrix)
    }
}

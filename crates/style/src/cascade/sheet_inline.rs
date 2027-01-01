//! 单条属性与内联 `style="..."` 声明解析入口（`sheet.rs` 私有子模块）。

#[cfg(feature = "runtime-css")]
use std::sync::Arc;

#[cfg(feature = "runtime-css")]
use zenui_css_ir::selector::{
    ComplexSelector, CompoundSelector, PseudoClass, SelectorList, SimpleSelector,
};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::parser::{parse_inline_style, parse_inline_style_full_cascade};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::value::validate_declaration_value_str;

use super::super::capability::CapabilityMatrix;
#[cfg(feature = "runtime-css")]
use super::super::capability::CapabilityProfile;
#[cfg(feature = "runtime-css")]
use super::super::caps::{CapabilityFlags, required_caps_for_decl};
#[cfg(feature = "runtime-css")]
use super::super::decl_validate::is_valid_full_cascade_decl;
#[cfg(feature = "runtime-css")]
use super::super::deps::{RelationDeps, RuleRelationPlan};
#[cfg(feature = "runtime-css")]
use super::super::property::{PropertyId, StandardProperty};
use super::super::value::Decl;
#[cfg(feature = "runtime-css")]
use super::super::value::DeclInternError;
use super::SheetParseError;
#[cfg(feature = "runtime-css")]
use super::{CompiledRule, CompiledSheet, CompiledSheetData, next_sheet_identity_id};

/// 按能力矩阵解析单条 `property: value` CSS 属性声明（供 `style:<prop>` 与 `style:--<var>` 共用）。
///
/// 在拼接交由内联解析器之前，先以 CSS 词法器校验属性名无语法注入，并拒绝值文本在
/// 顶层（括号/方括号/花括号深度为 0）包含 `;`，随后再断言原始解析结果恰好产生一条同名声明，
/// 从源头杜绝分号偷渡第二条 CSS 声明。空/纯空白值返回空列表（表示不发射/移除该声明）。
pub(crate) fn parse_single_property_decls(
    property: &str,
    value: &str,
    matrix: CapabilityMatrix,
) -> Result<Vec<Decl>, SheetParseError> {
    #[cfg(not(feature = "runtime-css"))]
    {
        parse_static_single_property(property, value, matrix)
    }
    #[cfg(feature = "runtime-css")]
    {
        let trimmed_prop = property.trim();
        if trimmed_prop.is_empty() || trimmed_prop != property {
            return Err(SheetParseError::Parse(format!(
                "invalid CSS property name `{property}`"
            )));
        }
        let prop_tokens = zenui_css_value_parse::lexer::tokenize(trimmed_prop)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?;
        if prop_tokens.len() != 1
            || !matches!(
                prop_tokens[0].token,
                zenui_css_value_parse::lexer::CssToken::Ident(_)
            )
        {
            return Err(SheetParseError::Parse(format!(
                "invalid CSS property name `{property}`"
            )));
        }

        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let value_tokens = zenui_css_value_parse::lexer::tokenize(trimmed)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?;
        let mut delims: Vec<u8> = Vec::new();
        let mut has_significant = false;
        for spanned in &value_tokens {
            match &spanned.token {
                zenui_css_value_parse::lexer::CssToken::Whitespace => {}
                zenui_css_value_parse::lexer::CssToken::Function(_)
                | zenui_css_value_parse::lexer::CssToken::LeftParen => {
                    has_significant = true;
                    delims.push(b')');
                }
                zenui_css_value_parse::lexer::CssToken::LeftBracket => {
                    has_significant = true;
                    delims.push(b']');
                }
                zenui_css_value_parse::lexer::CssToken::LeftBrace => {
                    has_significant = true;
                    delims.push(b'}');
                }
                zenui_css_value_parse::lexer::CssToken::RightParen => {
                    has_significant = true;
                    if delims.pop() != Some(b')') {
                        return Err(SheetParseError::Parse(
                            "unbalanced closing delimiter in single-property CSS value".to_owned(),
                        ));
                    }
                }
                zenui_css_value_parse::lexer::CssToken::RightBracket => {
                    has_significant = true;
                    if delims.pop() != Some(b']') {
                        return Err(SheetParseError::Parse(
                            "unbalanced closing delimiter in single-property CSS value".to_owned(),
                        ));
                    }
                }
                zenui_css_value_parse::lexer::CssToken::RightBrace => {
                    has_significant = true;
                    if delims.pop() != Some(b'}') {
                        return Err(SheetParseError::Parse(
                            "unbalanced closing delimiter in single-property CSS value".to_owned(),
                        ));
                    }
                }
                zenui_css_value_parse::lexer::CssToken::Semicolon if delims.is_empty() => {
                    return Err(SheetParseError::Parse(
                        "single-property CSS value must not contain top-level `;`".to_owned(),
                    ));
                }
                _ => {
                    has_significant = true;
                }
            }
        }
        if !delims.is_empty() {
            return Err(SheetParseError::Parse(
                "unclosed delimiter in single-property CSS value".to_owned(),
            ));
        }
        if !has_significant {
            return Err(SheetParseError::Parse(
                "single-property CSS value contains no value tokens".to_owned(),
            ));
        }

        let css = format!("{trimmed_prop}: {trimmed}");
        let is_full = matrix.profile() == CapabilityProfile::FullCascade;
        let parsed = if is_full {
            parse_inline_style_full_cascade(&css)
        } else {
            parse_inline_style(&css)
        }
        .map_err(|e| SheetParseError::Parse(e.to_string()))?;
        if parsed.len() != 1 || !parsed[0].property.eq_ignore_ascii_case(trimmed_prop) {
            return Err(SheetParseError::Parse(format!(
                "single-property CSS value for `{trimmed_prop}` must produce exactly one declaration"
            )));
        }
        let decl = &parsed[0];
        let mut prepared = Vec::with_capacity(1);
        if is_full {
            if PropertyId::is_valid_custom_name(&decl.property) {
                if validate_declaration_value_str(&decl.raw_value, false, true).is_err() {
                    return Ok(Vec::new());
                }
            } else if let Some(std_prop) =
                StandardProperty::from_css_name(&decl.property.to_ascii_lowercase())
                && !is_valid_full_cascade_decl(std_prop, &decl.value, Some(&decl.raw_value))
            {
                return Ok(Vec::new());
            }
            match Decl::prepare_from_parsed(decl) {
                Ok(p) => prepared.push(p),
                Err(DeclInternError::UnknownProperty(_)) => return Ok(Vec::new()),
                Err(e) => return Err(SheetParseError::Intern(e)),
            }
        } else {
            matrix.check_inline_declaration(decl)?;
            prepared.push(Decl::prepare_from_parsed(decl)?);
        }
        let (decls, _) = Decl::commit_prepared_batch(prepared, &[])?;
        Ok(decls)
    }
}

/// 按能力矩阵解析并过滤内联 CSS 声明串，供 `InlineDecl::parse_css` 与
/// `Parse::run(ParseInput::StyleText(..))` 共用，保证两条内联入口语义完全一致。
#[cfg(feature = "runtime-css")]
pub(crate) fn parse_inline_decls(
    inline: &str,
    matrix: CapabilityMatrix,
) -> Result<Vec<Decl>, SheetParseError> {
    let is_full = matrix.profile() == CapabilityProfile::FullCascade;
    let parsed = if is_full {
        parse_inline_style_full_cascade(inline)
    } else {
        parse_inline_style(inline)
    }
    .map_err(|e| SheetParseError::Parse(e.to_string()))?;
    let mut prepared = Vec::with_capacity(parsed.len());
    for decl in &parsed {
        if is_full {
            if PropertyId::is_valid_custom_name(&decl.property) {
                if validate_declaration_value_str(&decl.raw_value, false, true).is_err() {
                    continue;
                }
            } else if let Some(std_prop) =
                StandardProperty::from_css_name(&decl.property.to_ascii_lowercase())
                && !is_valid_full_cascade_decl(std_prop, &decl.value, Some(&decl.raw_value))
            {
                continue;
            }
            match Decl::prepare_from_parsed(decl) {
                Ok(p) => prepared.push(p),
                Err(DeclInternError::UnknownProperty(_)) => {}
                Err(e) => return Err(SheetParseError::Intern(e)),
            }
        } else {
            matrix.check_inline_declaration(decl)?;
            prepared.push(Decl::prepare_from_parsed(decl)?);
        }
    }
    let (decls, _) = Decl::commit_prepared_batch(prepared, &[])?;
    Ok(decls)
}

/// 直接将内联 `style` 声明列表解析为单条 `:scope` 规则的 [`CompiledSheet`]，
/// 杜绝字符串拼接导致的 `}` 规则逃逸注入。
#[cfg(feature = "runtime-css")]
pub(crate) fn parse_inline_as_scope_sheet(
    inline: &str,
    matrix: CapabilityMatrix,
) -> Result<CompiledSheet, SheetParseError> {
    let decls = parse_inline_decls(inline, matrix)?;
    let mut required_caps = CapabilityFlags::NONE;
    for &decl in &decls {
        required_caps = required_caps.union(required_caps_for_decl(decl));
    }
    let mut rules = Vec::new();
    if !decls.is_empty() {
        let selector = SelectorList {
            selectors: vec![ComplexSelector {
                head: CompoundSelector {
                    element: None,
                    simples: vec![SimpleSelector::PseudoClass(PseudoClass::Scope)],
                    pseudo_element: None,
                },
                tail: Vec::new(),
            }],
        };
        rules.push(CompiledRule {
            selector,
            conditions: Arc::from([]),
            decls: Arc::from(decls),
            rule_order: 0,
            layer: None,
            label: None,
            match_subject_directly: true,
            targets_descendants: false,
            descendant_filter: None,
            plan: RuleRelationPlan::default(),
        });
    }
    Ok(CompiledSheet {
        data: Arc::new(CompiledSheetData {
            identity_id: next_sheet_identity_id(),
            rules,
            properties: Vec::new(),
            keyframes: Vec::new(),
            keyframe_conditions: Vec::new(),
            keyframe_layers: Vec::new(),
            hooks: Vec::new(),
            layer_order: Vec::new(),
            checked_current: matrix.profile() == CapabilityProfile::Current,
            required_caps,
            theme_defaults: Arc::from([]),
            theme_defaults_ast: Arc::from([]),
            deps: RelationDeps::default(),
            targets_descendants: false,
            descendant_has_container_queries: false,
            pseudo_element_mask: super::super::types::PseudoElementMask::NONE,
            descendant_pseudo_element_mask: super::super::types::PseudoElementMask::NONE,
            self_viewport_media: super::super::viewport_deps::ViewportMediaDeps::default(),
            descendant_viewport_media: super::super::viewport_deps::ViewportMediaDeps::default(),
        }),
    })
}

/// 剥离声明末尾至多一个顶层 `!important`（允许 `!` 与 `important` 间存在空白），返回 `(主体文本, important)`。
#[cfg(not(feature = "runtime-css"))]
fn strip_static_trailing_important(trimmed: &str) -> (&str, bool) {
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 10 && bytes[bytes.len() - 9..].eq_ignore_ascii_case(b"important") {
        let mut j = bytes.len() - 9;
        while j > 0 && bytes[j - 1].is_ascii_whitespace() {
            j -= 1;
        }
        if j > 0 && bytes[j - 1] == b'!' {
            let head = trimmed[..j - 1].trim_ascii_end();
            if super::super::static_value_parse::is_safe_static_value_syntax(head) {
                return (head, true);
            }
        }
    }
    (trimmed, false)
}

/// 纯静态模式下的单属性 `property: value` 声明构造（零 `zenui-css-value-parse`）。
///
/// 严格 fail-closed：拒绝非法属性名、顶层 `;`、`{`/`}`、未闭合分组、注释与不支持的复杂表达式；
/// 支持尾部 `!important` 与静态 AST 值解析（对齐 `runtime-css` 语义）。
#[cfg(not(feature = "runtime-css"))]
fn parse_static_single_property(
    property: &str,
    value: &str,
    matrix: CapabilityMatrix,
) -> Result<Vec<Decl>, SheetParseError> {
    use zenui_css_ir::value::{CssColor, CssValue};

    use super::super::capability::{
        CapabilityError, CapabilityProfile, CapabilityStatus, RuleTargetContext, cap_hint,
        cap_reason,
    };
    use super::super::capability_resolve::check_standard_decl_parts_for_current;
    use super::super::decl_validate::is_valid_full_cascade_decl;
    use super::super::property::{
        InternCapacityError, MAX_INTERNED_NAME_BYTES, PropertyId, StandardProperty,
    };
    use super::super::static_value_parse::{is_safe_static_value_syntax, parse_static_css_value};
    use super::super::value::{
        CascadeSystemColor, CascadeWideKeyword, CompactColor, CompactUnit, DeclInternError,
        F32Bits, NamedColorId, StagedBlobPoolEntry, Value, css_value_contains_attr,
        css_value_contains_var,
    };
    use super::super::value_helpers::needs_raw_lexeme_preservation;

    let trimmed_prop = property.trim();
    if trimmed_prop.is_empty() || trimmed_prop != property {
        return Err(SheetParseError::Parse(format!(
            "invalid CSS property name `{property}`"
        )));
    }
    let prop_bytes = trimmed_prop.as_bytes();
    let valid_ident_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80;
    let valid_prop_ident = prop_bytes.iter().all(|&b| valid_ident_byte(b))
        && !prop_bytes[0].is_ascii_digit()
        && !(prop_bytes[0] == b'-' && (prop_bytes.len() == 1 || prop_bytes[1].is_ascii_digit()))
        && trimmed_prop != "--";
    if !valid_prop_ident {
        return Err(SheetParseError::Parse(format!(
            "invalid CSS property name `{property}`"
        )));
    }

    let trimmed_full = value.trim();
    if trimmed_full.is_empty() {
        return Ok(Vec::new());
    }
    let (trimmed, important) = strip_static_trailing_important(trimmed_full);
    if !is_safe_static_value_syntax(trimmed) {
        return Err(SheetParseError::Parse(
            "single-property CSS value contains disallowed syntax or unbalanced delimiters"
                .to_owned(),
        ));
    }

    let is_full = matrix.profile() == CapabilityProfile::FullCascade;
    if PropertyId::is_valid_custom_name(trimmed_prop) {
        if trimmed_prop.len() > MAX_INTERNED_NAME_BYTES {
            return Err(SheetParseError::Intern(DeclInternError::PropertyCapacity(
                InternCapacityError,
            )));
        }
        if trimmed.is_empty() {
            let (ids, _, _) = Decl::commit_decoded_blob_tables(&[trimmed_prop], Vec::new(), &[])?;
            return Ok(vec![Decl::new(
                PropertyId::Custom(ids[0]),
                Value::Empty,
                important,
            )]);
        }
        let ast = parse_static_css_value(trimmed).ok_or(SheetParseError::UnsupportedInput(
            "complex dynamic custom property value requires the `runtime-css` feature",
        ))?;
        if let CssValue::Wide(kw) = ast {
            let (ids, _, _) = Decl::commit_decoded_blob_tables(&[trimmed_prop], Vec::new(), &[])?;
            return Ok(vec![Decl::new(
                PropertyId::Custom(ids[0]),
                Value::Wide(CascadeWideKeyword::from_css(kw)),
                important,
            )]);
        }
        let staged = StagedBlobPoolEntry::prepare_custom(ast, trimmed, trimmed)?;
        let (ids, pool_ids, _) =
            Decl::commit_decoded_blob_tables(&[trimmed_prop], vec![staged], &[])?;
        return Ok(vec![Decl::new(
            PropertyId::Custom(ids[0]),
            Value::CustomRaw(pool_ids[0]),
            important,
        )]);
    }

    if trimmed.is_empty() {
        return Err(SheetParseError::Parse(
            "single-property CSS value contains no value tokens".to_owned(),
        ));
    }

    let lower = if trimmed_prop.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(trimmed_prop.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(trimmed_prop)
    };
    let Some(std_prop) = StandardProperty::from_css_name(lower.as_ref()) else {
        if is_full {
            return Ok(Vec::new());
        }
        return Err(SheetParseError::Capability(CapabilityError::new(
            trimmed_prop,
            CapabilityStatus::Unsupported {
                reason: cap_reason!("unknown CSS property"),
                suggestion: cap_hint!("check the property spelling or use a `--custom` property"),
            },
        )));
    };

    let ast = parse_static_css_value(trimmed).ok_or(SheetParseError::UnsupportedInput(
        "complex dynamic CSS single-property value requires the `runtime-css` feature",
    ))?;
    if is_full {
        if !is_valid_full_cascade_decl(std_prop, &ast, Some(trimmed)) {
            return Ok(Vec::new());
        }
    } else {
        check_standard_decl_parts_for_current(
            std_prop,
            &ast,
            Some(trimmed),
            RuleTargetContext::INLINE,
        )?;
    }

    let preserve_raw = needs_raw_lexeme_preservation(std_prop, trimmed);
    let inline_val = if preserve_raw {
        None
    } else {
        match &ast {
            CssValue::Empty => Some(Value::Empty),
            CssValue::Wide(kw) => Some(Value::Wide(CascadeWideKeyword::from_css(*kw))),
            CssValue::Number(v) if v.is_finite() => F32Bits::from_f64_exact(*v).map(Value::Number),
            CssValue::Percentage(v) if v.is_finite() => {
                F32Bits::from_f64_exact(*v).map(Value::Percentage)
            }
            CssValue::Dimension { value: v, unit } if v.is_finite() => CompactUnit::from_css(unit)
                .zip(F32Bits::from_f64_exact(*v))
                .map(|(u, b)| Value::Dimension(b, u)),
            CssValue::Color(CssColor::Hex(rgba)) => Some(Value::Color(CompactColor::Srgba(*rgba))),
            CssValue::Color(CssColor::Named {
                name, raw: None, ..
            }) => NamedColorId::from_name(name).map(|id| Value::Color(CompactColor::Named(id))),
            CssValue::Color(CssColor::CurrentColor(None)) => {
                Some(Value::Color(CompactColor::CurrentColor))
            }
            CssValue::Color(CssColor::System { color, raw: None }) => Some(Value::Color(
                CompactColor::System(CascadeSystemColor::from_css(*color)),
            )),
            _ => None,
        }
    };
    let val = if let Some(v) = inline_val {
        v
    } else {
        let tag_is_var = matches!(ast, CssValue::Var { .. });
        let tag_is_ident = matches!(ast, CssValue::Ident(_));
        let tag_is_calc = matches!(ast, CssValue::Calc(_));
        let raw_opt =
            (preserve_raw || css_value_contains_var(&ast) || css_value_contains_attr(&ast))
                .then_some(trimmed);
        let staged = StagedBlobPoolEntry::prepare_css(ast, raw_opt)?;
        let (_, pool_ids, _) = Decl::commit_decoded_blob_tables(&[], vec![staged], &[])?;
        if tag_is_var {
            Value::Var(pool_ids[0])
        } else if tag_is_ident {
            Value::Ident(pool_ids[0])
        } else if tag_is_calc {
            Value::Calc(pool_ids[0])
        } else {
            Value::Complex(pool_ids[0])
        }
    };
    Ok(vec![Decl::new(
        PropertyId::Standard(std_prop),
        val,
        important,
    )])
}

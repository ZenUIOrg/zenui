//! 统一的 CSS Properties & Values API Level 1 `@property` 语法解析与校验。
//!
//! 供以下三处共用，消除能力矩阵、工作表构建期与运行期自定义属性解析之间的规则分叉：
//! 1. `CapabilityMatrix::CURRENT` 的 `@property` 准入校验（保留 2D/3D/S03 诊断）；
//! 2. `CapabilityMatrix::FULL_CASCADE` 构表期的 `@property` 注册过滤（非法注册静默忽略）；
//! 3. `resolve_custom` 运行期对元素级已注册自定义属性值的全语法校验。

#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::at_rule::PropertyRule;
use zenui_css_value_parse::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css_value_parse::property_syntax::{
    CssSyntaxDef, parse_syntax_string, parse_syntax_tokens,
};
use zenui_css_value_parse::value::{
    CalcExpr, CssColor, CssValue, ListSeparator, Unit, parse_value,
};

use super::calc_eval::{
    CalcContext, EvalQty, clamp_css_angle_deg, clamp_css_percent, css_saturate_i32, eval_css_qty,
    eval_length_px, format_css_number, format_css_px, format_px_percent_text,
};
use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{
    CalcExpected, calc_contains_percentage, check_calc_type, is_angle_unit, is_angle_value,
    is_color_value, is_finite_calc_expected, is_finite_number, is_frequency_unit,
    is_length_percentage, is_length_value, is_non_negative_length_value, is_number_or_percentage,
    is_resolution_unit, is_time_unit,
};
use super::capability_images::{is_full_cascade_image_value, is_image_value, is_url_value};
use super::capability_values::as_custom_ident_lower;
use super::color_eval::{ColorEvalCtx, eval_css_color};
#[cfg(feature = "runtime-css")]
use super::property::PropertyId;
use super::resolve_current_color::{
    collapse_light_dark_ast, css_value_contains_current_color,
    format_color_preserving_current_color,
};
use super::resolve_custom::reparse_substituted_value;
use super::sheet::PropertySyntax;
#[cfg(feature = "runtime-css")]
use super::sheet::RegisteredProperty;
use super::shorthand::serialize_css_value_raw;
use super::value::{css_value_contains_attr, css_value_contains_var};

pub(crate) use zenui_css_value_parse::property_syntax::{
    CssSyntaxDef as ParsedPropertySyntax, SyntaxDataType, SyntaxMultiplier,
};

#[path = "property_syntax_facts.rs"]
mod facts;

use facts::{
    RawInitFacts, SyntaxComponentRef, SyntaxDataTypeRef, summarize_public_syntax_for_diag,
    visit_public_syntax_components,
};
pub(super) use facts::{ascii_lower_stack, truncate_diag_text};
pub(crate) use facts::{
    contains_font_relative_unit, contains_lh_unit, contains_light_dark_fn, contains_rlh_unit,
    contains_root_font_relative_unit, is_strict_integer_raw,
};

/// 按 CSS Properties & Values API Level 1 解析 `@property` `syntax` 描述串。
/// 拒绝 `*` 与其他分支联合、拒绝注释、拒绝非法/保留关键字、拒绝 `<transform-list>+` / `<transform-list>#`。
pub(crate) fn parse_property_syntax(raw: &str) -> Option<ParsedPropertySyntax> {
    parse_syntax_string(raw, true)
}

fn syntax_def_to_public(parsed: CssSyntaxDef) -> PropertySyntax {
    match parsed {
        ParsedPropertySyntax::Universal => PropertySyntax::Universal,
        ParsedPropertySyntax::Components(comps) => {
            let mut branches = Vec::with_capacity(comps.len());
            for comp in comps {
                let atom = match comp.data_type {
                    SyntaxDataType::Length => PropertySyntax::Length,
                    SyntaxDataType::Percentage => PropertySyntax::Percentage,
                    SyntaxDataType::LengthPercentage => PropertySyntax::LengthPercentage,
                    SyntaxDataType::Color => PropertySyntax::Color,
                    SyntaxDataType::Number => PropertySyntax::Number,
                    SyntaxDataType::Integer => PropertySyntax::Integer,
                    SyntaxDataType::Angle => PropertySyntax::Angle,
                    SyntaxDataType::Time => PropertySyntax::Time,
                    SyntaxDataType::Resolution => PropertySyntax::Resolution,
                    SyntaxDataType::CustomIdent => PropertySyntax::CustomIdent,
                    SyntaxDataType::String => PropertySyntax::StringVal,
                    SyntaxDataType::Url => PropertySyntax::Url,
                    SyntaxDataType::Image => PropertySyntax::Image,
                    SyntaxDataType::TransformFunction => PropertySyntax::TransformFunction,
                    SyntaxDataType::TransformList => PropertySyntax::TransformList,
                    SyntaxDataType::LiteralIdent(s) => PropertySyntax::Ident(s),
                };
                let wrapped = match comp.multiplier {
                    SyntaxMultiplier::Single => atom,
                    SyntaxMultiplier::Plus => PropertySyntax::Multiplier(Box::new(atom), '+'),
                    SyntaxMultiplier::Hash => PropertySyntax::Multiplier(Box::new(atom), '#'),
                };
                branches.push(wrapped);
            }
            if branches.len() == 1 {
                branches.into_iter().next().expect("checked len 1")
            } else {
                PropertySyntax::Union(branches)
            }
        }
    }
}

/// 将解析结果转换为对外 [`PropertySyntax`] 表示。
pub(crate) fn parse_public_property_syntax(raw: &str) -> Option<PropertySyntax> {
    parse_property_syntax(raw).map(syntax_def_to_public)
}

/// 从 `attr(... type(<syntax>))` 的已词法化记号流解析受允许的语法定义（禁止 `<url>`；`type(*)` 返回 `Some(None)`）。
pub(crate) fn parse_attr_type_syntax_tokens(
    tokens: &[SpannedToken],
) -> Option<Option<PropertySyntax>> {
    match parse_syntax_tokens(tokens, false)? {
        CssSyntaxDef::Universal => Some(None),
        other @ CssSyntaxDef::Components(_) => Some(Some(syntax_def_to_public(other))),
    }
}

fn is_absolute_length_unit(unit: &Unit) -> bool {
    matches!(unit, Unit::Px | Unit::Pt)
        || matches!(
            unit,
            Unit::Other(u) if matches!(
                u.to_ascii_lowercase().as_str(),
                "cm" | "mm" | "q" | "in" | "pc"
            )
        )
}

fn is_viewport_length_unit(unit: &Unit) -> bool {
    matches!(
        unit,
        Unit::Vw | Unit::Vh | Unit::Dvw | Unit::Dvh | Unit::Svw | Unit::Svh | Unit::Lvw | Unit::Lvh
    ) || matches!(
        unit,
        Unit::Other(u) if matches!(
            u.to_ascii_lowercase().as_str(),
            "vi" | "vb"
                | "vmin"
                | "vmax"
                | "svi"
                | "svb"
                | "svmin"
                | "svmax"
                | "lvi"
                | "lvb"
                | "lvmin"
                | "lvmax"
                | "dvi"
                | "dvb"
                | "dvmin"
                | "dvmax"
        )
    )
}

fn is_computationally_independent_length_unit(unit: &Unit) -> bool {
    is_absolute_length_unit(unit) || is_viewport_length_unit(unit)
}

fn is_context_free_non_length_unit(unit: &Unit) -> bool {
    is_angle_unit(unit) || is_time_unit(unit) || is_resolution_unit(unit) || is_frequency_unit(unit)
}

fn calc_has_relative_length_unit(expr: &CalcExpr) -> bool {
    let mut stack = vec![expr];
    while let Some(node) = stack.pop() {
        match node {
            CalcExpr::Dimension { unit, .. } => {
                if !is_computationally_independent_length_unit(unit)
                    && !is_context_free_non_length_unit(unit)
                {
                    return true;
                }
            }
            CalcExpr::Number(_)
            | CalcExpr::Const(_)
            | CalcExpr::Percentage(_)
            | CalcExpr::SizeKeyword
            | CalcExpr::Var { .. } => {}
            CalcExpr::Neg(inner) => stack.push(inner),
            CalcExpr::Add(a, b)
            | CalcExpr::Sub(a, b)
            | CalcExpr::Mul(a, b)
            | CalcExpr::Div(a, b) => {
                stack.push(a);
                stack.push(b);
            }
            CalcExpr::Min(xs) | CalcExpr::Max(xs) => stack.extend(xs.iter()),
            CalcExpr::Clamp(a, b, c) => {
                stack.push(a);
                stack.push(b);
                stack.push(c);
            }
            CalcExpr::MathFn { args, .. } => {
                for arg in args {
                    if let zenui_css_value_parse::value::CalcMathArg::Expr(e) = arg {
                        stack.push(e);
                    }
                }
            }
        }
    }
    false
}

/// 迭代检查 `@property initial-value` 是否计算独立（允许绝对长度与视口相对长度，禁止 `var()`、`attr()`、CSS 全局关键字及字号/行高/容器相对单位）。
pub(crate) fn is_computationally_independent(val: &CssValue) -> bool {
    if css_value_contains_var(val) || css_value_contains_attr(val) {
        return false;
    }
    let mut stack = vec![val];
    while let Some(node) = stack.pop() {
        match node {
            CssValue::Wide(_) => return false,
            CssValue::RawTokens(raw) => {
                let ok = tokenize(raw).is_ok_and(|tokens| {
                    tokens.iter().all(|t| match &t.token {
                        CssToken::Function(name) => !matches!(
                            name.to_ascii_lowercase().as_str(),
                            "var" | "env" | "attr" | "if"
                        ),
                        CssToken::Dimension { unit, .. } => {
                            let u = Unit::from_css(unit);
                            is_computationally_independent_length_unit(&u)
                                || is_context_free_non_length_unit(&u)
                        }
                        _ => true,
                    })
                });
                if !ok {
                    return false;
                }
            }
            CssValue::Dimension { unit, .. } => {
                if !is_computationally_independent_length_unit(unit)
                    && !is_context_free_non_length_unit(unit)
                {
                    return false;
                }
            }
            CssValue::Calc(expr) => {
                if calc_has_relative_length_unit(expr) {
                    return false;
                }
            }
            CssValue::List { items, .. } => stack.extend(items.iter()),
            CssValue::Function { name, args } => {
                if matches!(
                    name.to_ascii_lowercase().as_str(),
                    "var" | "env" | "attr" | "if"
                ) {
                    return false;
                }
                stack.extend(args.iter());
            }
            CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => stack.push(inner),
            CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
                stack.push(r);
                stack.push(g);
                stack.push(b);
                if let Some(a) = alpha {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::Hsl { h, s, l, alpha, .. }) => {
                stack.push(h);
                stack.push(s);
                stack.push(l);
                if let Some(a) = alpha {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
                stack.push(l);
                stack.push(c);
                stack.push(h);
                if let Some(a) = alpha {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
                stack.push(&left.color);
                stack.push(&right.color);
                if let Some(p) = &left.percentage {
                    stack.push(p);
                }
                if let Some(p) = &right.percentage {
                    stack.push(p);
                }
            }
            _ => {}
        }
    }
    true
}

fn is_transform_angle_arg(v: &CssValue) -> bool {
    is_angle_value(v) || matches!(v, CssValue::Number(n) if *n == 0.0)
}

pub(crate) fn is_s01_2d_transform_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    let mut buf = [0u8; 16];
    let Some(lower) = ascii_lower_stack(name, &mut buf) else {
        return false;
    };
    match lower {
        "translate" => (1..=2).contains(&args.len()) && args.iter().all(is_length_percentage),
        "translatex" | "translatey" => args.len() == 1 && is_length_percentage(&args[0]),
        "scale" => (1..=2).contains(&args.len()) && args.iter().all(is_number_or_percentage),
        "scalex" | "scaley" => args.len() == 1 && is_number_or_percentage(&args[0]),
        "rotate" | "rotatez" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        "skew" => (1..=2).contains(&args.len()) && args.iter().all(is_transform_angle_arg),
        "skewx" | "skewy" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        "matrix" => args.len() == 6 && args.iter().all(is_finite_number),
        _ => false,
    }
}

pub(crate) fn is_3d_transform_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    let mut buf = [0u8; 16];
    let Some(lower) = ascii_lower_stack(name, &mut buf) else {
        return false;
    };
    match lower {
        "translatez" => args.len() == 1 && is_length_value(&args[0]),
        "translate3d" => {
            args.len() == 3
                && is_length_percentage(&args[0])
                && is_length_percentage(&args[1])
                && is_length_value(&args[2])
        }
        "scalez" => args.len() == 1 && is_number_or_percentage(&args[0]),
        "scale3d" => args.len() == 3 && args.iter().all(is_number_or_percentage),
        "rotatex" | "rotatey" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        "rotate3d" => {
            args.len() == 4
                && args[..3].iter().all(is_finite_number)
                && is_transform_angle_arg(&args[3])
        }
        "matrix3d" => args.len() == 16 && args.iter().all(is_finite_number),
        "perspective" => {
            args.len() == 1
                && (matches!(&args[0], CssValue::Ident(s) if s.eq_ignore_ascii_case("none"))
                    || is_non_negative_length_value(&args[0]))
        }
        _ => false,
    }
}

pub(crate) fn is_any_2d_transform_fn(v: &CssValue) -> bool {
    is_s01_2d_transform_fn(v)
}

pub(crate) fn is_any_transform_fn(v: &CssValue) -> bool {
    is_any_2d_transform_fn(v) || is_3d_transform_fn(v)
}

fn matches_transform_component_ref(
    comp: SyntaxComponentRef<'_>,
    v: &CssValue,
    pred: fn(&CssValue) -> bool,
) -> bool {
    let check_single = |item: &CssValue| match comp.data_type {
        SyntaxDataTypeRef::TransformFunction => pred(item),
        SyntaxDataTypeRef::TransformList => match item {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => !items.is_empty() && items.iter().all(pred),
            other => pred(other),
        },
        _ => false,
    };
    match comp.multiplier {
        SyntaxMultiplier::Single => check_single(v),
        SyntaxMultiplier::Plus => match v {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => !items.is_empty() && items.iter().all(check_single),
            CssValue::List {
                separator: ListSeparator::Comma,
                ..
            }
            | CssValue::Empty => false,
            other => check_single(other),
        },
        SyntaxMultiplier::Hash => match v {
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } => !items.is_empty() && items.iter().all(check_single),
            CssValue::Empty => false,
            other => check_single(other),
        },
    }
}

fn value_contains_transform_kind(v: &CssValue, pred: fn(&CssValue) -> bool) -> bool {
    let mut stack = vec![v];
    while let Some(node) = stack.pop() {
        match node {
            CssValue::List { items, .. } => stack.extend(items.iter()),
            other => {
                if pred(other) {
                    return true;
                }
            }
        }
    }
    false
}

/// 校验通用语法 `syntax: "*"` 的 `initial-value` 词法合法性（单源复用 `zenui-css` `<declaration-value>` 校验）。
pub(crate) fn is_valid_universal_initial_value(raw_init: &str) -> bool {
    let Ok(toks) = tokenize(raw_init) else {
        return false;
    };
    if zenui_css_value_parse::value::validate_declaration_value_tokens(&toks, 0, false).is_err() {
        return false;
    }
    let mut non_ws_count = 0usize;
    let mut single_ident: Option<&str> = None;
    for tok in &toks {
        match &tok.token {
            CssToken::Whitespace => continue,
            CssToken::Function(f)
                if f.eq_ignore_ascii_case("env") || f.eq_ignore_ascii_case("if") =>
            {
                return false;
            }
            CssToken::Ident(ident) if non_ws_count == 0 => {
                single_ident = Some(ident.as_str());
            }
            _ => {}
        }
        non_ws_count += 1;
    }
    if non_ws_count == 1
        && let Some(ident) = single_ident
        && ["initial", "inherit", "unset", "revert", "revert-layer"]
            .iter()
            .any(|kw| ident.eq_ignore_ascii_case(kw))
    {
        return false;
    }
    true
}

fn matches_single_syntax_type(
    dt: &SyntaxDataType,
    v: &CssValue,
    allow_relative_lengths: bool,
    full_cascade: bool,
) -> bool {
    match dt {
        SyntaxDataType::Length => match v {
            CssValue::Dimension { value, unit } => {
                value.is_finite()
                    && (if allow_relative_lengths {
                        if full_cascade {
                            super::capability_calc::is_full_cascade_length_unit(unit)
                        } else {
                            super::capability_calc::is_length_unit(unit)
                        }
                    } else {
                        is_computationally_independent_length_unit(unit)
                    })
            }
            CssValue::Number(n) => *n == 0.0,
            CssValue::Calc(expr) => {
                !calc_contains_percentage(expr)
                    && (allow_relative_lengths || !calc_has_relative_length_unit(expr))
                    && if full_cascade {
                        eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                            .is_some_and(|q| q.to_px().is_some())
                    } else {
                        check_calc_type(expr, CalcExpected::Length, false)
                    }
            }
            _ => false,
        },
        SyntaxDataType::Percentage => match v {
            CssValue::Percentage(p) => p.is_finite(),
            CssValue::Calc(expr) => {
                if full_cascade {
                    (allow_relative_lengths || !calc_has_relative_length_unit(expr))
                        && eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                            .is_some_and(|q| matches!(q, EvalQty::Percent(_)))
                } else {
                    is_finite_calc_expected(expr, CalcExpected::Percentage)
                }
            }
            _ => false,
        },
        SyntaxDataType::LengthPercentage => {
            matches_single_syntax_type(
                &SyntaxDataType::Length,
                v,
                allow_relative_lengths,
                full_cascade,
            ) || matches_single_syntax_type(
                &SyntaxDataType::Percentage,
                v,
                allow_relative_lengths,
                full_cascade,
            ) || matches!(
                v,
                CssValue::Calc(expr)
                    if (allow_relative_lengths || !calc_has_relative_length_unit(expr))
                        && if full_cascade {
                            eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                                .is_some_and(|q| q.is_length_percentage())
                        } else {
                            check_calc_type(expr, CalcExpected::LengthPercentage, false)
                        }
            )
        }
        SyntaxDataType::Number => match v {
            CssValue::Number(n) => n.is_finite(),
            CssValue::Calc(expr) => {
                if full_cascade {
                    (allow_relative_lengths || !calc_has_relative_length_unit(expr))
                        && eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                            .is_some_and(|q| q.to_number().is_some())
                } else {
                    is_finite_calc_expected(expr, CalcExpected::Number)
                }
            }
            _ => false,
        },
        SyntaxDataType::Integer => match v {
            CssValue::Number(n) => n.is_finite() && n.fract() == 0.0,
            CssValue::Calc(expr) => {
                if full_cascade {
                    (allow_relative_lengths || !calc_has_relative_length_unit(expr))
                        && eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                            .is_some_and(|q| q.to_number().is_some())
                } else {
                    is_finite_calc_expected(expr, CalcExpected::Number)
                }
            }
            _ => false,
        },
        SyntaxDataType::Angle => match v {
            CssValue::Dimension { value, unit } => {
                value.is_finite() && matches!(unit, Unit::Deg | Unit::Rad | Unit::Grad | Unit::Turn)
            }
            CssValue::Calc(expr) => {
                if calc_contains_percentage(expr) {
                    return false;
                }
                if full_cascade {
                    (allow_relative_lengths || !calc_has_relative_length_unit(expr))
                        && eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                            .is_some_and(|q| q.to_deg().is_some())
                } else {
                    is_finite_calc_expected(expr, CalcExpected::Angle)
                }
            }
            _ => false,
        },
        SyntaxDataType::Time => match v {
            CssValue::Dimension { value, unit } => {
                value.is_finite() && matches!(unit, Unit::S | Unit::Ms)
            }
            CssValue::Calc(expr) => {
                if calc_contains_percentage(expr) {
                    return false;
                }
                if full_cascade {
                    (allow_relative_lengths || !calc_has_relative_length_unit(expr))
                        && eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                            .is_some_and(|q| q.to_ms().is_some())
                } else {
                    is_finite_calc_expected(expr, CalcExpected::Time)
                }
            }
            _ => false,
        },
        SyntaxDataType::Resolution => match v {
            CssValue::Dimension { value, unit } => {
                value.is_finite() && *value >= 0.0 && is_resolution_unit(unit)
            }
            CssValue::Calc(expr) => {
                if calc_contains_percentage(expr) {
                    return false;
                }
                if full_cascade {
                    (allow_relative_lengths || !calc_has_relative_length_unit(expr))
                        && eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                            .is_some_and(|q| q.to_dppx().is_some())
                } else {
                    is_finite_calc_expected(expr, CalcExpected::Resolution)
                }
            }
            _ => false,
        },
        SyntaxDataType::Color => {
            if full_cascade {
                super::decl_validate::is_color(v)
            } else {
                is_color_value(v)
            }
        }
        SyntaxDataType::Url => is_url_value(v),
        SyntaxDataType::Image => {
            if full_cascade {
                is_full_cascade_image_value(v)
            } else {
                is_image_value(v)
            }
        }
        SyntaxDataType::TransformFunction => {
            if full_cascade {
                super::decl_validate_fn::is_full_cascade_transform_fn(v)
            } else {
                is_s01_2d_transform_fn(v)
            }
        }
        SyntaxDataType::TransformList => {
            let pred: fn(&CssValue) -> bool = if full_cascade {
                super::decl_validate_fn::is_full_cascade_transform_fn
            } else {
                is_s01_2d_transform_fn
            };
            match v {
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } => !items.is_empty() && items.iter().all(pred),
                other => pred(other),
            }
        }
        SyntaxDataType::String => matches!(v, CssValue::String(_)),
        SyntaxDataType::CustomIdent => {
            as_custom_ident_lower(v).is_some_and(|ident| ident != "default")
        }
        SyntaxDataType::LiteralIdent(_) => false,
    }
}

fn matches_single_syntax_type_ref(
    data_type: SyntaxDataTypeRef<'_>,
    v: &CssValue,
    allow_relative_lengths: bool,
    full_cascade: bool,
) -> bool {
    let owned_match = match data_type {
        SyntaxDataTypeRef::Length => &SyntaxDataType::Length,
        SyntaxDataTypeRef::Percentage => &SyntaxDataType::Percentage,
        SyntaxDataTypeRef::LengthPercentage => &SyntaxDataType::LengthPercentage,
        SyntaxDataTypeRef::Color => &SyntaxDataType::Color,
        SyntaxDataTypeRef::Number => &SyntaxDataType::Number,
        SyntaxDataTypeRef::Integer => &SyntaxDataType::Integer,
        SyntaxDataTypeRef::Angle => &SyntaxDataType::Angle,
        SyntaxDataTypeRef::Time => &SyntaxDataType::Time,
        SyntaxDataTypeRef::Resolution => &SyntaxDataType::Resolution,
        SyntaxDataTypeRef::CustomIdent => &SyntaxDataType::CustomIdent,
        SyntaxDataTypeRef::String => &SyntaxDataType::String,
        SyntaxDataTypeRef::Url => &SyntaxDataType::Url,
        SyntaxDataTypeRef::Image => &SyntaxDataType::Image,
        SyntaxDataTypeRef::TransformFunction => &SyntaxDataType::TransformFunction,
        SyntaxDataTypeRef::TransformList => &SyntaxDataType::TransformList,
        SyntaxDataTypeRef::LiteralIdent(_) => return false,
    };
    matches_single_syntax_type(owned_match, v, allow_relative_lengths, full_cascade)
}

fn matches_syntax_component_ref(
    comp: SyntaxComponentRef<'_>,
    val: &CssValue,
    facts: &RawInitFacts,
    allow_relative_lengths: bool,
    full_cascade: bool,
) -> bool {
    if let SyntaxDataTypeRef::LiteralIdent(expected) = comp.data_type {
        return facts.matches_literal_ident(expected, comp.multiplier);
    }
    if matches!(comp.data_type, SyntaxDataTypeRef::Integer) && !facts.top_level_numbers_are_ints {
        return false;
    }
    match comp.multiplier {
        SyntaxMultiplier::Single => matches_single_syntax_type_ref(
            comp.data_type,
            val,
            allow_relative_lengths,
            full_cascade,
        ),
        SyntaxMultiplier::Plus => match val {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => {
                !items.is_empty()
                    && items.iter().all(|item| {
                        matches_single_syntax_type_ref(
                            comp.data_type,
                            item,
                            allow_relative_lengths,
                            full_cascade,
                        )
                    })
            }
            CssValue::List {
                separator: ListSeparator::Comma,
                ..
            }
            | CssValue::Empty => false,
            other => matches_single_syntax_type_ref(
                comp.data_type,
                other,
                allow_relative_lengths,
                full_cascade,
            ),
        },
        SyntaxMultiplier::Hash => match val {
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } => {
                !items.is_empty()
                    && items.iter().all(|item| {
                        matches_single_syntax_type_ref(
                            comp.data_type,
                            item,
                            allow_relative_lengths,
                            full_cascade,
                        )
                    })
            }
            CssValue::Empty => false,
            other => matches_single_syntax_type_ref(
                comp.data_type,
                other,
                allow_relative_lengths,
                full_cascade,
            ),
        },
    }
}

/// 零克隆校验运行期自定义属性值是否匹配 [`PropertySyntax`]（迭代遍历 `Union`、单次词法化 `raw` 并按内置组合位掩码去重）。
pub(crate) fn matches_public_syntax_runtime(
    syntax: &PropertySyntax,
    val: &CssValue,
    raw: &str,
    full_cascade: bool,
) -> bool {
    if *syntax == PropertySyntax::Universal {
        return true;
    }
    if css_value_contains_var(val) || css_value_contains_attr(val) {
        return false;
    }
    let facts = RawInitFacts::from_raw(raw);
    let mut seen_typed: u64 = 0;
    let mut stack = vec![std::slice::from_ref(syntax)];
    while let Some(slice) = stack.pop() {
        let Some((node, rest)) = slice.split_first() else {
            continue;
        };
        if !rest.is_empty() {
            stack.push(rest);
        }
        match node {
            PropertySyntax::Universal => return true,
            PropertySyntax::Union(branches) => {
                if !branches.is_empty() {
                    stack.push(branches.as_slice());
                }
            }
            PropertySyntax::Multiplier(inner, mult) => {
                let m = match *mult {
                    '+' => SyntaxMultiplier::Plus,
                    '#' => SyntaxMultiplier::Hash,
                    _ => continue,
                };
                if let Some(dt) = SyntaxDataTypeRef::from_public_atom(inner)
                    && !matches!(dt, SyntaxDataTypeRef::TransformList)
                {
                    let comp = SyntaxComponentRef {
                        data_type: dt,
                        multiplier: m,
                    };
                    if let Some(bit) = comp.typed_dedup_bit() {
                        if (seen_typed & bit) != 0 {
                            continue;
                        }
                        seen_typed |= bit;
                    }
                    if matches_syntax_component_ref(comp, val, &facts, true, full_cascade) {
                        return true;
                    }
                }
            }
            atom => {
                if let Some(dt) = SyntaxDataTypeRef::from_public_atom(atom) {
                    let comp = SyntaxComponentRef {
                        data_type: dt,
                        multiplier: SyntaxMultiplier::Single,
                    };
                    if let Some(bit) = comp.typed_dedup_bit() {
                        if (seen_typed & bit) != 0 {
                            continue;
                        }
                        seen_typed |= bit;
                    }
                    if matches_syntax_component_ref(comp, val, &facts, true, full_cascade) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(feature = "runtime-css")]
fn is_valid_full_cascade_parsed_property(
    parsed_syntax: &ParsedPropertySyntax,
    initial_value: Option<&str>,
) -> bool {
    match parsed_syntax {
        ParsedPropertySyntax::Universal => {
            initial_value.is_none_or(is_valid_universal_initial_value)
        }
        ParsedPropertySyntax::Components(components) => {
            let Some(raw_init) = initial_value else {
                return false;
            };
            let Ok(parsed_val) = parse_value(raw_init) else {
                return false;
            };
            if !is_computationally_independent(&parsed_val) {
                return false;
            }
            let facts = RawInitFacts::from_raw(raw_init);
            let mut seen_typed: u64 = 0;
            components.iter().any(|comp| {
                let comp_ref = SyntaxComponentRef {
                    data_type: SyntaxDataTypeRef::from_owned(&comp.data_type),
                    multiplier: comp.multiplier,
                };
                if let Some(bit) = comp_ref.typed_dedup_bit() {
                    if (seen_typed & bit) != 0 {
                        return false;
                    }
                    seen_typed |= bit;
                }
                matches_syntax_component_ref(comp_ref, &parsed_val, &facts, false, true)
            })
        }
    }
}

/// 零克隆校验已解析的 `FULL_CASCADE` `@property` 语法树与初始值是否满足 CSS Properties & Values Level 1 规范
/// （供二进制载荷 `FULL_CASCADE` 路径复用同一单源校验）。
pub(super) fn is_valid_full_cascade_property_parts(
    syntax: &PropertySyntax,
    initial_value: Option<&str>,
) -> bool {
    if *syntax == PropertySyntax::Universal {
        return initial_value.is_none_or(is_valid_universal_initial_value);
    }
    let Some(raw_init) = initial_value else {
        return false;
    };
    let Ok(parsed_val) = parse_value(raw_init) else {
        return false;
    };
    if !is_computationally_independent(&parsed_val) {
        return false;
    }
    let facts = RawInitFacts::from_raw(raw_init);
    visit_public_syntax_components(syntax, |comp| {
        matches_syntax_component_ref(comp, &parsed_val, &facts, false, true)
    })
    .unwrap_or(false)
}

/// 校验 `FULL_CASCADE` 下的 `@property` 注册是否合法（非法时由构表层按规范静默忽略）。
#[cfg(feature = "runtime-css")]
pub(crate) fn is_valid_full_cascade_property_rule(rule: &PropertyRule) -> bool {
    if !PropertyId::is_valid_custom_name(&rule.name) || rule.inherits.is_none() {
        return false;
    }
    let Some(syntax_str) = rule.syntax.as_deref() else {
        return false;
    };
    let Some(parsed_syntax) = parse_property_syntax(syntax_str) else {
        return false;
    };
    is_valid_full_cascade_parsed_property(&parsed_syntax, rule.initial_value.as_deref())
}

#[cfg(feature = "runtime-css")]
fn check_parsed_syntax_initial_value(
    target: &str,
    syntax_desc: &str,
    parsed_syntax: &ParsedPropertySyntax,
    initial_value: Option<&str>,
) -> Result<(), CapabilityError> {
    match parsed_syntax {
        ParsedPropertySyntax::Universal => {
            if let Some(raw_init) = initial_value
                && !is_valid_universal_initial_value(raw_init)
            {
                let init_diag = truncate_diag_text(raw_init, 128);
                return Err(CapabilityError::new(
                    format!("{target} (initial-value: {init_diag})"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "`@property initial-value` must be a valid balanced declaration value without `var()` or CSS-wide keywords"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "provide a static balanced initial value or omit `initial-value` for `syntax: \"*\"`"
                        ),
                    },
                ));
            }
            Ok(())
        }
        ParsedPropertySyntax::Components(components) => {
            let Some(raw_init) = initial_value else {
                return Err(CapabilityError::new(
                    target,
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "typed `@property` registrations (non-`*` syntax) require an `initial-value`"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "add a computationally independent `initial-value` matching `syntax`"
                        ),
                    },
                ));
            };
            let parsed_val = parse_value(raw_init).map_err(|_| {
                let init_diag = truncate_diag_text(raw_init, 128);
                CapabilityError::new(
                    format!("{target} (initial-value: {init_diag})"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "malformed `@property initial-value`"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "provide a valid CSS value matching the declared `syntax`"
                        ),
                    },
                )
            })?;
            if !is_computationally_independent(&parsed_val) {
                let init_diag = truncate_diag_text(raw_init, 128);
                return Err(CapabilityError::new(
                    format!("{target} (initial-value: {init_diag})"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "`@property initial-value` must be computationally independent (no `var()`, CSS-wide keywords, or font/container-relative units)"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "use an absolute length (e.g. `0px`), color, percentage, number, or keyword"
                        ),
                    },
                ));
            }
            let facts = RawInitFacts::from_raw(raw_init);
            let mut seen_typed: u64 = 0;
            let mut matches_any_transform = false;
            let matched = components.iter().any(|comp| {
                let comp_ref = SyntaxComponentRef {
                    data_type: SyntaxDataTypeRef::from_owned(&comp.data_type),
                    multiplier: comp.multiplier,
                };
                if let Some(bit) = comp_ref.typed_dedup_bit() {
                    if (seen_typed & bit) != 0 {
                        return false;
                    }
                    seen_typed |= bit;
                }
                if !matches_any_transform
                    && matches_transform_component_ref(comp_ref, &parsed_val, is_any_transform_fn)
                {
                    matches_any_transform = true;
                }
                matches_syntax_component_ref(comp_ref, &parsed_val, &facts, false, false)
            });
            if !matched {
                let syn_diag = truncate_diag_text(syntax_desc, 128);
                let init_diag = truncate_diag_text(raw_init, 128);
                if matches_any_transform
                    && value_contains_transform_kind(&parsed_val, is_3d_transform_fn)
                {
                    return Err(CapabilityError::new(
                        format!("{target} (syntax: {syn_diag}, initial-value: {init_diag})"),
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "3D transforms are outside ZenUI's 2D paint transform model"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use 2D `translate`, `scale`, or `rotate`"
                            ),
                        },
                    ));
                }
                return Err(CapabilityError::new(
                    format!("{target} (syntax: {syn_diag}, initial-value: {init_diag})"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "`@property initial-value` does not match the declared `syntax`"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "ensure `initial-value` conforms to one of the types listed in `syntax`"
                        ),
                    },
                ));
            }
            Ok(())
        }
    }
}

/// 在 `CURRENT` resolve 入口复核未经 `CURRENT` 审核样式表中的已编译 `@property` 注册。
#[cfg(feature = "runtime-css")]
pub(super) fn check_registered_property_for_current(
    prop: &RegisteredProperty,
) -> Result<(), CapabilityError> {
    check_registered_property_parts_for_current(
        prop.name.as_str(),
        &prop.syntax,
        prop.initial_value.as_deref(),
    )
}

/// 零克隆校验 `CURRENT` 下已解码的 `@property` 语法与初始值（不克隆 `PropertySyntax`，
/// 仅在错误路径生成 ≤ 128 字节有界诊断摘要，并单次词法化 `initial-value` 避免 Union 退化）。
pub(super) fn check_registered_property_parts_for_current(
    name: &str,
    syntax: &PropertySyntax,
    initial_value: Option<&str>,
) -> Result<(), CapabilityError> {
    let target = format!("@property {name}");
    if *syntax == PropertySyntax::Universal {
        if let Some(raw_init) = initial_value
            && !is_valid_universal_initial_value(raw_init)
        {
            let init_diag = truncate_diag_text(raw_init, 128);
            return Err(CapabilityError::new(
                format!("{target} (initial-value: {init_diag})"),
                CapabilityStatus::Unsupported {
                    reason: crate::cascade::capability::cap_reason!(
                        "`@property initial-value` must be a valid balanced declaration value without `var()` or CSS-wide keywords"
                    ),
                    suggestion: crate::cascade::capability::cap_hint!(
                        "provide a static balanced initial value or omit `initial-value` for `syntax: \"*\"`"
                    ),
                },
            ));
        }
        return Ok(());
    }
    let Some(raw_init) = initial_value else {
        if visit_public_syntax_components(syntax, |_| false).is_none() {
            let syn_diag = summarize_public_syntax_for_diag(syntax);
            return Err(CapabilityError::new(
                format!("{target} (syntax: {syn_diag})"),
                CapabilityStatus::Unsupported {
                    reason: crate::cascade::capability::cap_reason!(
                        "invalid CSS `@property` `syntax` definition"
                    ),
                    suggestion: crate::cascade::capability::cap_hint!(
                        "use `\"*\"`, a supported lowercase `<type>`, or `|`-separated valid components"
                    ),
                },
            ));
        }
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "typed `@property` registrations (non-`*` syntax) require an `initial-value`"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "add a computationally independent `initial-value` matching `syntax`"
                ),
            },
        ));
    };
    let parsed_val = parse_value(raw_init).map_err(|_| {
        let init_diag = truncate_diag_text(raw_init, 128);
        CapabilityError::new(
            format!("{target} (initial-value: {init_diag})"),
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "malformed `@property initial-value`"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "provide a valid CSS value matching the declared `syntax`"
                ),
            },
        )
    })?;
    if !is_computationally_independent(&parsed_val) {
        let init_diag = truncate_diag_text(raw_init, 128);
        return Err(CapabilityError::new(
            format!("{target} (initial-value: {init_diag})"),
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "`@property initial-value` must be computationally independent (no `var()`, CSS-wide keywords, or font/container-relative units)"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "use an absolute length (e.g. `0px`), color, percentage, number, or keyword"
                ),
            },
        ));
    }
    let facts = RawInitFacts::from_raw(raw_init);
    let mut matches_any_transform = false;
    let Some(matched) = visit_public_syntax_components(syntax, |comp| {
        if !matches_any_transform
            && matches_transform_component_ref(comp, &parsed_val, is_any_transform_fn)
        {
            matches_any_transform = true;
        }
        matches_syntax_component_ref(comp, &parsed_val, &facts, false, false)
    }) else {
        let syn_diag = summarize_public_syntax_for_diag(syntax);
        return Err(CapabilityError::new(
            format!("{target} (syntax: {syn_diag})"),
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "invalid CSS `@property` `syntax` definition"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "use `\"*\"`, a supported lowercase `<type>`, or `|`-separated valid components"
                ),
            },
        ));
    };
    if !matched {
        let syn_diag = summarize_public_syntax_for_diag(syntax);
        let init_diag = truncate_diag_text(raw_init, 128);
        if matches_any_transform && value_contains_transform_kind(&parsed_val, is_3d_transform_fn) {
            return Err(CapabilityError::new(
                format!("{target} (syntax: {syn_diag}, initial-value: {init_diag})"),
                CapabilityStatus::Unsupported {
                    reason: crate::cascade::capability::cap_reason!(
                        "3D transforms are outside ZenUI's 2D paint transform model"
                    ),
                    suggestion: crate::cascade::capability::cap_hint!(
                        "use 2D `translate`, `scale`, or `rotate`"
                    ),
                },
            ));
        }
        return Err(CapabilityError::new(
            format!("{target} (syntax: {syn_diag}, initial-value: {init_diag})"),
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "`@property initial-value` does not match the declared `syntax`"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "ensure `initial-value` conforms to one of the types listed in `syntax`"
                ),
            },
        ));
    }
    Ok(())
}

/// 按 CSS Properties & Values API Level 1 与 S01 能力边界校验 `@property` 规则。
#[cfg(feature = "runtime-css")]
pub(super) fn check_property_rule(rule: &PropertyRule) -> Result<(), CapabilityError> {
    let target = format!("@property {}", truncate_diag_text(&rule.name, 128));
    if !PropertyId::is_valid_custom_name(&rule.name) {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "`@property` name must be a valid custom property starting with `--`"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "use a custom property name such as `--my-token`"
                ),
            },
        ));
    }
    if rule.name.len() > super::property::MAX_INTERNED_NAME_BYTES {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "`@property` name exceeds maximum byte length (1024 bytes)"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "shorten the custom property name within ZenUI's size limits"
                ),
            },
        ));
    }
    if rule
        .initial_value
        .as_deref()
        .is_some_and(|v| v.len() > super::value::MAX_INTERNED_VALUE_BYTES)
    {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "`@property` `initial-value` exceeds maximum byte length (65536 bytes)"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "shorten the `@property` `initial-value` within ZenUI's size limits"
                ),
            },
        ));
    }
    if rule.inherits.is_none() {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "`@property` requires an `inherits: true | false` descriptor"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "declare `inherits: false;` or `inherits: true;`"
                ),
            },
        ));
    }
    let Some(syntax_str) = rule.syntax.as_deref() else {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "`@property` requires a `syntax` descriptor"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "declare `syntax: \"*\";` or a typed syntax such as `syntax: \"<length>\";`"
                ),
            },
        ));
    };
    let Some(parsed_syntax) = parse_property_syntax(syntax_str) else {
        let syn_diag = truncate_diag_text(syntax_str, 128);
        return Err(CapabilityError::new(
            format!("{target} (syntax: {syn_diag:?})"),
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "invalid CSS `@property` `syntax` string"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "use `\"*\"`, a supported lowercase `<type>` (e.g. `<length>`, `<color>`, `<percentage>`), or `|`-separated valid components"
                ),
            },
        ));
    };
    let syntax_desc = format!("{:?}", truncate_diag_text(syntax_str, 128));
    check_parsed_syntax_initial_value(
        &target,
        &syntax_desc,
        &parsed_syntax,
        rule.initial_value.as_deref(),
    )
}

/// 校验并规范化已注册 `@property` 的运行时计算值（支持 `+`/`#` 乘法器逐项绝对化、`calc(% + em)`
/// 绝对化与 `<color>` 下 `currentColor` 保留）。
pub(crate) fn validate_syntax_value(
    syntax: &PropertySyntax,
    raw: &str,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
    full_cascade: bool,
) -> Option<String> {
    if *syntax == PropertySyntax::Universal {
        return Some(raw.to_owned());
    }
    let val = reparse_substituted_value("--p", raw)?;
    if css_value_contains_var(&val) || css_value_contains_attr(&val) {
        return None;
    }
    let facts = RawInitFacts::from_raw(raw);
    format_validated_syntax_value(syntax, &val, raw, &facts, calc, color_ctx, full_cascade)
}

fn format_validated_syntax_value(
    syntax: &PropertySyntax,
    val: &CssValue,
    raw: &str,
    facts: &RawInitFacts,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
    full_cascade: bool,
) -> Option<String> {
    let mut seen_typed: u64 = 0;
    let mut stack = vec![std::slice::from_ref(syntax)];
    while let Some(slice) = stack.pop() {
        let Some((node, rest)) = slice.split_first() else {
            continue;
        };
        if !rest.is_empty() {
            stack.push(rest);
        }
        match node {
            PropertySyntax::Universal => return Some(raw.to_owned()),
            PropertySyntax::Union(branches) => {
                if !branches.is_empty() {
                    stack.push(branches.as_slice());
                }
            }
            PropertySyntax::Multiplier(inner, sep) => {
                let multiplier = match *sep {
                    '+' => SyntaxMultiplier::Plus,
                    '#' => SyntaxMultiplier::Hash,
                    _ => continue,
                };
                let Some(dt) = SyntaxDataTypeRef::from_public_atom(inner) else {
                    continue;
                };
                if matches!(dt, SyntaxDataTypeRef::TransformList) {
                    continue;
                }
                let comp = SyntaxComponentRef {
                    data_type: dt,
                    multiplier,
                };
                if let Some(bit) = comp.typed_dedup_bit() {
                    if (seen_typed & bit) != 0 {
                        continue;
                    }
                    seen_typed |= bit;
                }
                if !matches_syntax_component_ref(comp, val, facts, true, full_cascade) {
                    continue;
                }
                let expected_sep = if *sep == '#' {
                    ListSeparator::Comma
                } else {
                    ListSeparator::Space
                };
                let items: &[CssValue] = match val {
                    CssValue::List { separator, items } if *separator == expected_sep => {
                        items.as_slice()
                    }
                    other => std::slice::from_ref(other),
                };
                let joiner = if *sep == '#' { ", " } else { " " };
                if let PropertySyntax::Ident(expected) = inner.as_ref() {
                    let escaped = zenui_css_value_parse::at_rule::escape_css_ident(expected);
                    return Some(vec![escaped.as_str(); items.len()].join(joiner));
                }
                let mut formatted = Vec::with_capacity(items.len());
                let mut ok = true;
                for item in items {
                    let item_raw = serialize_css_value_raw(item);
                    if let Some(s) =
                        format_validated_leaf_syntax(inner, item, &item_raw, calc, color_ctx)
                    {
                        formatted.push(s);
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    return Some(formatted.join(joiner));
                }
            }
            leaf => {
                let Some(dt) = SyntaxDataTypeRef::from_public_atom(leaf) else {
                    continue;
                };
                let comp = SyntaxComponentRef {
                    data_type: dt,
                    multiplier: SyntaxMultiplier::Single,
                };
                if let Some(bit) = comp.typed_dedup_bit() {
                    if (seen_typed & bit) != 0 {
                        continue;
                    }
                    seen_typed |= bit;
                }
                if !matches_syntax_component_ref(comp, val, facts, true, full_cascade) {
                    continue;
                }
                if let Some(s) = format_validated_leaf_syntax(leaf, val, raw, calc, color_ctx) {
                    return Some(s);
                }
            }
        }
    }
    None
}

fn format_validated_leaf_syntax(
    syntax: &PropertySyntax,
    val: &CssValue,
    raw: &str,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    match syntax {
        PropertySyntax::Universal => Some(raw.to_owned()),
        PropertySyntax::Length => {
            let px = eval_length_px(val, calc)?;
            Some(format_css_px(px))
        }
        PropertySyntax::Percentage => match eval_css_qty(val, calc)? {
            EvalQty::Percent(p) => Some(format!(
                "{}%",
                format_css_number(clamp_css_percent(p, false))
            )),
            _ => None,
        },
        PropertySyntax::LengthPercentage => {
            let is_calc = matches!(val, CssValue::Calc(_));
            match eval_css_qty(val, calc)? {
                EvalQty::Px(px) => Some(format_css_px(px)),
                EvalQty::Number(0.0) if !is_calc => Some("0px".to_owned()),
                EvalQty::Percent(p) => Some(format!(
                    "{}%",
                    format_css_number(clamp_css_percent(p, false))
                )),
                EvalQty::PxPercent { px, pct } => Some(format_px_percent_text(px, pct, false)),
                EvalQty::DeferredMath(node) => Some(node.to_css_string()),
                _ => None,
            }
        }
        PropertySyntax::Color => {
            let collapsed = collapse_light_dark_ast(val, color_ctx)?;
            let c = eval_css_color(&collapsed, color_ctx)?;
            if css_value_contains_current_color(&collapsed) {
                return format_color_preserving_current_color(&collapsed, color_ctx);
            }
            Some(c.to_css_string())
        }
        PropertySyntax::Number => {
            let n = eval_css_qty(val, calc)?.to_number()?;
            Some(format_css_number(n))
        }
        PropertySyntax::Integer => match val {
            CssValue::Number(n)
                if n.is_finite() && n.fract() == 0.0 && is_strict_integer_raw(raw) =>
            {
                Some(css_saturate_i32(*n).to_string())
            }
            CssValue::Calc(_) => {
                let n = eval_css_qty(val, calc)?.to_number()?;
                Some(css_saturate_i32(n).to_string())
            }
            _ => None,
        },
        PropertySyntax::Angle => match eval_css_qty(val, calc)? {
            EvalQty::Deg(d) => Some(format!("{}deg", format_css_number(clamp_css_angle_deg(d)))),
            _ => None,
        },
        PropertySyntax::Time => match eval_css_qty(val, calc)? {
            EvalQty::Ms(ms) => Some(format!("{}s", format_css_number(ms / 1000.0))),
            _ => None,
        },
        PropertySyntax::TransformFunction | PropertySyntax::TransformList => {
            Some(super::resolve_format_fx::format_transform_list(val, calc))
        }
        PropertySyntax::Resolution => {
            let dppx = eval_css_qty(val, calc)?.to_dppx()?;
            let clamped = if dppx.is_nan() || dppx <= 0.0 {
                0.0
            } else {
                dppx
            };
            Some(format!("{}dppx", format_css_number(clamped)))
        }
        PropertySyntax::CustomIdent | PropertySyntax::Ident(_) => {
            Some(super::value::extract_ident_text(val).map_or_else(
                || zenui_css_value_parse::lexer::trim_css_ascii_ws(raw).to_owned(),
                |s| zenui_css_value_parse::at_rule::escape_css_ident(&s),
            ))
        }
        PropertySyntax::StringVal => Some(match val {
            CssValue::String(s) => super::resolve_custom::escape_css_string_literal(s),
            _ => zenui_css_value_parse::lexer::trim_css_ascii_ws(raw).to_owned(),
        }),
        PropertySyntax::Url | PropertySyntax::Image => Some(match val {
            CssValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
                if let [CssValue::String(u)] = args.as_slice() {
                    format!(
                        "url({})",
                        super::resolve_custom::escape_css_string_literal(u)
                    )
                } else {
                    zenui_css_value_parse::lexer::trim_css_ascii_ws(raw).to_owned()
                }
            }
            _ => zenui_css_value_parse::lexer::trim_css_ascii_ws(raw).to_owned(),
        }),
        PropertySyntax::Union(_) | PropertySyntax::Multiplier(_, _) => None,
    }
}

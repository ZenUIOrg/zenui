//! 统一的 CSS Properties & Values API Level 1 `@property` 语法解析与校验。
//!
//! 供以下三处共用，消除能力矩阵、工作表构建期与运行期自定义属性解析之间的规则分叉：
//! 1. `CapabilityMatrix::CURRENT` 的 `@property` 准入校验（保留 2D/3D/S03 诊断）；
//! 2. `CapabilityMatrix::FULL_CASCADE` 构表期的 `@property` 注册过滤（非法注册静默忽略）；
//! 3. `resolve_custom` 运行期对元素级已注册自定义属性值的全语法校验。

use zenui_css::at_rule::PropertyRule;
use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::value::{
    CalcExpr, ColorMixStop, CssColor, CssValue, HueInterpolationMethod, ListSeparator, Unit,
    parse_value,
};

use super::calc_eval::{
    CalcContext, EvalQty, css_saturate_i32, eval_angle_deg, eval_css_qty, eval_length_px,
    eval_time_ms, format_css_number, format_css_px, format_length_percentage,
};
use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{
    CalcExpected, as_ident_lower, calc_contains_percentage, check_calc_type, is_angle_unit,
    is_angle_value, is_color_value, is_finite_calc_expected, is_finite_number, is_frequency_unit,
    is_length_percentage, is_length_value, is_non_negative_length_value, is_number_or_percentage,
    is_resolution_unit, is_time_unit, top_level_numbers_are_integers, value_contains_var,
};
use super::capability_images::{is_full_cascade_image_value, is_image_value, is_url_value};
use super::capability_values::as_custom_ident_lower;
use super::color_eval::{ColorEvalCtx, color_space_css_name, eval_css_color};
use super::property::PropertyId;
use super::resolve_custom::reparse_substituted_value;
use super::sheet::PropertySyntax;
use super::shorthand::serialize_css_value_raw;
use super::types::{ColorSchemePref, FixedPercent, FixedPx, LengthPercentage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyntaxMultiplier {
    Single,
    Plus,
    Hash,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum SyntaxDataType {
    Length,
    Number,
    Percentage,
    LengthPercentage,
    Color,
    Image,
    Url,
    Integer,
    Angle,
    Time,
    Resolution,
    TransformFunction,
    TransformList,
    String,
    CustomIdent,
    LiteralIdent(String),
}

pub(crate) struct SyntaxComponent {
    pub(crate) data_type: SyntaxDataType,
    pub(crate) multiplier: SyntaxMultiplier,
}

pub(crate) enum ParsedPropertySyntax {
    Universal,
    Components(Vec<SyntaxComponent>),
}

/// 按 CSS Properties & Values API Level 1 解析 `@property` `syntax` 描述串。
/// 拒绝 `*` 与其他分支联合、拒绝非法/保留关键字、拒绝 `<transform-list>+` / `<transform-list>#`。
pub(crate) fn parse_property_syntax(raw: &str) -> Option<ParsedPropertySyntax> {
    let trimmed = raw.trim_ascii();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "*" {
        return Some(ParsedPropertySyntax::Universal);
    }
    let mut components = Vec::new();
    for segment in trimmed.split('|') {
        let comp = segment.trim_ascii();
        if comp.is_empty() {
            return None;
        }
        let (base, multiplier) = if let Some(rest) = comp.strip_suffix('+') {
            (rest, SyntaxMultiplier::Plus)
        } else if let Some(rest) = comp.strip_suffix('#') {
            (rest, SyntaxMultiplier::Hash)
        } else {
            (comp, SyntaxMultiplier::Single)
        };
        if base.is_empty() || base != base.trim_ascii() {
            return None;
        }
        let data_type = if base.starts_with('<') && base.ends_with('>') {
            match base {
                "<length>" => SyntaxDataType::Length,
                "<number>" => SyntaxDataType::Number,
                "<percentage>" => SyntaxDataType::Percentage,
                "<length-percentage>" => SyntaxDataType::LengthPercentage,
                "<color>" => SyntaxDataType::Color,
                "<image>" => SyntaxDataType::Image,
                "<url>" => SyntaxDataType::Url,
                "<integer>" => SyntaxDataType::Integer,
                "<angle>" => SyntaxDataType::Angle,
                "<time>" => SyntaxDataType::Time,
                "<resolution>" => SyntaxDataType::Resolution,
                "<transform-function>" => SyntaxDataType::TransformFunction,
                "<transform-list>" => {
                    if multiplier != SyntaxMultiplier::Single {
                        return None;
                    }
                    SyntaxDataType::TransformList
                }
                "<string>" => SyntaxDataType::String,
                "<custom-ident>" => SyntaxDataType::CustomIdent,
                _ => return None,
            }
        } else {
            let tokens = tokenize(base).ok()?;
            let [tok] = tokens.as_slice() else {
                return None;
            };
            let CssToken::Ident(ident) = &tok.token else {
                return None;
            };
            if matches!(
                ident.to_ascii_lowercase().as_str(),
                "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
            ) {
                return None;
            }
            SyntaxDataType::LiteralIdent(ident.clone())
        };
        components.push(SyntaxComponent {
            data_type,
            multiplier,
        });
    }
    (!components.is_empty()).then_some(ParsedPropertySyntax::Components(components))
}

/// 将解析结果转换为对外 [`PropertySyntax`] 表示。
pub(crate) fn parse_public_property_syntax(raw: &str) -> Option<PropertySyntax> {
    let parsed = parse_property_syntax(raw)?;
    Some(match parsed {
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
    })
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
    match expr {
        CalcExpr::Dimension { unit, .. } => {
            !is_computationally_independent_length_unit(unit)
                && !is_context_free_non_length_unit(unit)
        }
        CalcExpr::Number(_)
        | CalcExpr::Const(_)
        | CalcExpr::Percentage(_)
        | CalcExpr::Var { .. } => false,
        CalcExpr::Neg(inner) => calc_has_relative_length_unit(inner),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) | CalcExpr::Div(a, b) => {
            calc_has_relative_length_unit(a) || calc_has_relative_length_unit(b)
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => xs.iter().any(calc_has_relative_length_unit),
        CalcExpr::Clamp(a, b, c) => {
            calc_has_relative_length_unit(a)
                || calc_has_relative_length_unit(b)
                || calc_has_relative_length_unit(c)
        }
        CalcExpr::MathFn { args, .. } => args.iter().any(|arg| match arg {
            zenui_css::value::CalcMathArg::Expr(e) => calc_has_relative_length_unit(e),
            zenui_css::value::CalcMathArg::Keyword(_) => false,
        }),
    }
}

/// 检查 `@property initial-value` 是否计算独立（允许绝对长度与视口相对长度，禁止 `var()`、CSS 全局关键字及字号/行高/容器相对单位）。
pub(crate) fn is_computationally_independent(val: &CssValue) -> bool {
    if value_contains_var(val) {
        return false;
    }
    match val {
        CssValue::Wide(_) => false,
        CssValue::Dimension { unit, .. } => {
            is_computationally_independent_length_unit(unit)
                || is_context_free_non_length_unit(unit)
        }
        CssValue::Calc(expr) => !calc_has_relative_length_unit(expr),
        CssValue::List { items, .. } => items.iter().all(is_computationally_independent),
        CssValue::Function { name, args } => {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "var" | "env" | "attr" | "if"
            ) && args.iter().all(is_computationally_independent)
        }
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            is_computationally_independent(inner)
        }
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            is_computationally_independent(r)
                && is_computationally_independent(g)
                && is_computationally_independent(b)
                && alpha.as_deref().is_none_or(is_computationally_independent)
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha }) => {
            is_computationally_independent(h)
                && is_computationally_independent(s)
                && is_computationally_independent(l)
                && alpha.as_deref().is_none_or(is_computationally_independent)
        }
        CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
            is_computationally_independent(l)
                && is_computationally_independent(c)
                && is_computationally_independent(h)
                && alpha.as_deref().is_none_or(is_computationally_independent)
        }
        CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
            is_computationally_independent(&left.color)
                && is_computationally_independent(&right.color)
                && left
                    .percentage
                    .as_ref()
                    .is_none_or(is_computationally_independent)
                && right
                    .percentage
                    .as_ref()
                    .is_none_or(is_computationally_independent)
        }
        _ => true,
    }
}

fn is_transform_angle_arg(v: &CssValue) -> bool {
    is_angle_value(v) || matches!(v, CssValue::Number(n) if *n == 0.0)
}

pub(crate) fn is_s01_2d_transform_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "translate" => (1..=2).contains(&args.len()) && args.iter().all(is_length_percentage),
        "translatex" | "translatey" => args.len() == 1 && is_length_percentage(&args[0]),
        "scale" => (1..=2).contains(&args.len()) && args.iter().all(is_number_or_percentage),
        "scalex" | "scaley" => args.len() == 1 && is_number_or_percentage(&args[0]),
        "rotate" | "rotatez" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        _ => false,
    }
}

pub(crate) fn is_3d_transform_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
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
                && (as_ident_lower(&args[0]).as_deref() == Some("none")
                    || is_non_negative_length_value(&args[0]))
        }
        _ => false,
    }
}

pub(crate) fn is_s03_2d_transform_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "skew" => (1..=2).contains(&args.len()) && args.iter().all(is_transform_angle_arg),
        "skewx" | "skewy" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        "matrix" => args.len() == 6 && args.iter().all(is_finite_number),
        _ => false,
    }
}

pub(crate) fn is_any_2d_transform_fn(v: &CssValue) -> bool {
    is_s01_2d_transform_fn(v) || is_s03_2d_transform_fn(v)
}

pub(crate) fn is_any_transform_fn(v: &CssValue) -> bool {
    is_any_2d_transform_fn(v) || is_3d_transform_fn(v)
}

fn matches_transform_component_with(
    comp: &SyntaxComponent,
    v: &CssValue,
    pred: fn(&CssValue) -> bool,
) -> bool {
    let check_single = |item: &CssValue| match comp.data_type {
        SyntaxDataType::TransformFunction => pred(item),
        SyntaxDataType::TransformList => match item {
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
    match v {
        CssValue::List { items, .. } => items
            .iter()
            .any(|item| value_contains_transform_kind(item, pred)),
        other => pred(other),
    }
}

/// 按 CSS Properties & Values Level 1 对字面 `<custom-ident>` 执行码点级大小写敏感匹配。
pub(crate) fn matches_literal_ident_component(
    expected: &str,
    multiplier: SyntaxMultiplier,
    raw: &str,
) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    let non_ws: Vec<&CssToken> = tokens
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    match multiplier {
        SyntaxMultiplier::Single => {
            matches!(non_ws.as_slice(), [CssToken::Ident(actual)] if actual == expected)
        }
        SyntaxMultiplier::Plus => {
            !non_ws.is_empty()
                && non_ws
                    .iter()
                    .all(|tok| matches!(tok, CssToken::Ident(actual) if actual == expected))
        }
        SyntaxMultiplier::Hash => {
            if non_ws.is_empty() {
                return false;
            }
            let mut expect_ident = true;
            for tok in &non_ws {
                if expect_ident {
                    if !matches!(tok, CssToken::Ident(actual) if actual == expected) {
                        return false;
                    }
                } else if !matches!(tok, CssToken::Comma) {
                    return false;
                }
                expect_ident = !expect_ident;
            }
            !expect_ident
        }
    }
}

/// 校验通用语法 `syntax: "*"` 的 `initial-value` 词法合法性。
pub(crate) fn is_valid_universal_initial_value(raw_init: &str) -> bool {
    let Ok(toks) = tokenize(raw_init) else {
        return false;
    };
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Delim {
        Paren,
        Bracket,
        Brace,
    }
    let mut stack = Vec::new();
    let mut non_ws_count = 0usize;
    let mut single_ident: Option<&str> = None;
    for tok in &toks {
        match &tok.token {
            CssToken::Whitespace => continue,
            CssToken::Semicolon if stack.is_empty() => return false,
            CssToken::Function(f) => {
                if matches!(
                    f.to_ascii_lowercase().as_str(),
                    "var" | "env" | "attr" | "if"
                ) {
                    return false;
                }
                stack.push(Delim::Paren);
            }
            CssToken::LeftParen => stack.push(Delim::Paren),
            CssToken::LeftBracket => stack.push(Delim::Bracket),
            CssToken::LeftBrace => stack.push(Delim::Brace),
            CssToken::RightParen => {
                if stack.pop() != Some(Delim::Paren) {
                    return false;
                }
            }
            CssToken::RightBracket => {
                if stack.pop() != Some(Delim::Bracket) {
                    return false;
                }
            }
            CssToken::RightBrace => {
                if stack.pop() != Some(Delim::Brace) {
                    return false;
                }
            }
            CssToken::Ident(ident) if non_ws_count == 0 => {
                single_ident = Some(ident.as_str());
            }
            _ => {}
        }
        non_ws_count += 1;
    }
    if !stack.is_empty() {
        return false;
    }
    if non_ws_count == 1
        && let Some(ident) = single_ident
        && matches!(
            ident.to_ascii_lowercase().as_str(),
            "initial" | "inherit" | "unset" | "revert" | "revert-layer"
        )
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
                        super::capability_calc::is_full_cascade_length_unit(unit)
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
                                .is_some_and(|q| q.to_length_percentage().is_some())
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

fn matches_syntax_component(
    comp: &SyntaxComponent,
    val: &CssValue,
    raw: &str,
    allow_relative_lengths: bool,
    full_cascade: bool,
) -> bool {
    if let SyntaxDataType::LiteralIdent(expected) = &comp.data_type {
        return matches_literal_ident_component(expected, comp.multiplier, raw);
    }
    if matches!(comp.data_type, SyntaxDataType::Integer) && !top_level_numbers_are_integers(raw) {
        return false;
    }
    match comp.multiplier {
        SyntaxMultiplier::Single => {
            matches_single_syntax_type(&comp.data_type, val, allow_relative_lengths, full_cascade)
        }
        SyntaxMultiplier::Plus => match val {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => {
                !items.is_empty()
                    && items.iter().all(|item| {
                        matches_single_syntax_type(
                            &comp.data_type,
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
            other => matches_single_syntax_type(
                &comp.data_type,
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
                        matches_single_syntax_type(
                            &comp.data_type,
                            item,
                            allow_relative_lengths,
                            full_cascade,
                        )
                    })
            }
            CssValue::Empty => false,
            other => matches_single_syntax_type(
                &comp.data_type,
                other,
                allow_relative_lengths,
                full_cascade,
            ),
        },
    }
}

/// 校验运行期自定义属性值是否匹配 [`PropertySyntax`]（覆盖全部语法原子、`Union` 与 `+`/`#` 列表）。
pub(crate) fn matches_public_syntax_runtime(
    syntax: &PropertySyntax,
    val: &CssValue,
    raw: &str,
) -> bool {
    match syntax {
        PropertySyntax::Universal => true,
        PropertySyntax::Union(branches) => branches
            .iter()
            .any(|b| matches_public_syntax_runtime(b, val, raw)),
        PropertySyntax::Multiplier(inner, mult) => {
            let m = if *mult == '+' {
                SyntaxMultiplier::Plus
            } else {
                SyntaxMultiplier::Hash
            };
            let Some(dt) = public_atom_to_data_type(inner) else {
                return false;
            };
            let comp = SyntaxComponent {
                data_type: dt,
                multiplier: m,
            };
            matches_syntax_component(&comp, val, raw, true, true)
        }
        atom => {
            let Some(dt) = public_atom_to_data_type(atom) else {
                return false;
            };
            let comp = SyntaxComponent {
                data_type: dt,
                multiplier: SyntaxMultiplier::Single,
            };
            matches_syntax_component(&comp, val, raw, true, true)
        }
    }
}

fn public_atom_to_data_type(atom: &PropertySyntax) -> Option<SyntaxDataType> {
    Some(match atom {
        PropertySyntax::Length => SyntaxDataType::Length,
        PropertySyntax::Percentage => SyntaxDataType::Percentage,
        PropertySyntax::LengthPercentage => SyntaxDataType::LengthPercentage,
        PropertySyntax::Color => SyntaxDataType::Color,
        PropertySyntax::Number => SyntaxDataType::Number,
        PropertySyntax::Integer => SyntaxDataType::Integer,
        PropertySyntax::Angle => SyntaxDataType::Angle,
        PropertySyntax::Time => SyntaxDataType::Time,
        PropertySyntax::Resolution => SyntaxDataType::Resolution,
        PropertySyntax::CustomIdent => SyntaxDataType::CustomIdent,
        PropertySyntax::StringVal => SyntaxDataType::String,
        PropertySyntax::Url => SyntaxDataType::Url,
        PropertySyntax::Image => SyntaxDataType::Image,
        PropertySyntax::TransformFunction => SyntaxDataType::TransformFunction,
        PropertySyntax::TransformList => SyntaxDataType::TransformList,
        PropertySyntax::Ident(s) => SyntaxDataType::LiteralIdent(s.clone()),
        PropertySyntax::Universal | PropertySyntax::Union(_) | PropertySyntax::Multiplier(_, _) => {
            return None;
        }
    })
}

/// 校验 `FULL_CASCADE` 下的 `@property` 注册是否合法（非法时由构表层按规范静默忽略）。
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
    match parsed_syntax {
        ParsedPropertySyntax::Universal => rule
            .initial_value
            .as_deref()
            .is_none_or(is_valid_universal_initial_value),
        ParsedPropertySyntax::Components(components) => {
            let Some(raw_init) = rule.initial_value.as_deref() else {
                return false;
            };
            let Ok(parsed_val) = parse_value(raw_init) else {
                return false;
            };
            if !is_computationally_independent(&parsed_val) {
                return false;
            }
            components
                .iter()
                .any(|comp| matches_syntax_component(comp, &parsed_val, raw_init, false, true))
        }
    }
}

/// 按 CSS Properties & Values API Level 1 与 S01 能力边界校验 `@property` 规则。
pub(super) fn check_property_rule(rule: &PropertyRule) -> Result<(), CapabilityError> {
    let target = format!("@property {}", rule.name);
    if !PropertyId::is_valid_custom_name(&rule.name) {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: "`@property` name must be a valid custom property starting with `--`",
                suggestion: "use a custom property name such as `--my-token`",
            },
        ));
    }
    if rule.inherits.is_none() {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: "`@property` requires an `inherits: true | false` descriptor",
                suggestion: "declare `inherits: false;` or `inherits: true;`",
            },
        ));
    }
    let Some(syntax_str) = rule.syntax.as_deref() else {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: "`@property` requires a `syntax` descriptor",
                suggestion: "declare `syntax: \"*\";` or a typed syntax such as `syntax: \"<length>\";`",
            },
        ));
    };
    let Some(parsed_syntax) = parse_property_syntax(syntax_str) else {
        return Err(CapabilityError::new(
            format!("{target} (syntax: {syntax_str:?})"),
            CapabilityStatus::Unsupported {
                reason: "invalid CSS `@property` `syntax` string",
                suggestion: "use `\"*\"`, a supported lowercase `<type>` (e.g. `<length>`, `<color>`, `<percentage>`), or `|`-separated valid components",
            },
        ));
    };
    match parsed_syntax {
        ParsedPropertySyntax::Universal => {
            if let Some(raw_init) = rule.initial_value.as_deref()
                && !is_valid_universal_initial_value(raw_init)
            {
                return Err(CapabilityError::new(
                    format!("{target} (initial-value: {raw_init})"),
                    CapabilityStatus::Unsupported {
                        reason: "`@property initial-value` must be a valid balanced declaration value without `var()` or CSS-wide keywords",
                        suggestion: "provide a static balanced initial value or omit `initial-value` for `syntax: \"*\"`",
                    },
                ));
            }
            Ok(())
        }
        ParsedPropertySyntax::Components(components) => {
            let Some(raw_init) = rule.initial_value.as_deref() else {
                return Err(CapabilityError::new(
                    target,
                    CapabilityStatus::Unsupported {
                        reason: "typed `@property` registrations (non-`*` syntax) require an `initial-value`",
                        suggestion: "add a computationally independent `initial-value` matching `syntax`",
                    },
                ));
            };
            let parsed_val = parse_value(raw_init).map_err(|_| {
                CapabilityError::new(
                    format!("{target} (initial-value: {raw_init})"),
                    CapabilityStatus::Unsupported {
                        reason: "malformed `@property initial-value`",
                        suggestion: "provide a valid CSS value matching the declared `syntax`",
                    },
                )
            })?;
            if !is_computationally_independent(&parsed_val) {
                return Err(CapabilityError::new(
                    format!("{target} (initial-value: {raw_init})"),
                    CapabilityStatus::Unsupported {
                        reason: "`@property initial-value` must be computationally independent (no `var()`, CSS-wide keywords, or font/container-relative units)",
                        suggestion: "use an absolute length (e.g. `0px`), color, percentage, number, or keyword",
                    },
                ));
            }
            if !components
                .iter()
                .any(|comp| matches_syntax_component(comp, &parsed_val, raw_init, false, false))
            {
                let matches_any_transform = components.iter().any(|comp| {
                    matches_transform_component_with(comp, &parsed_val, is_any_transform_fn)
                });
                if matches_any_transform
                    && value_contains_transform_kind(&parsed_val, is_3d_transform_fn)
                {
                    return Err(CapabilityError::new(
                        format!("{target} (syntax: {syntax_str:?}, initial-value: {raw_init})"),
                        CapabilityStatus::Unsupported {
                            reason: "3D transforms are outside ZenUI's 2D paint transform model",
                            suggestion: "use 2D `translate`, `scale`, or `rotate`",
                        },
                    ));
                }
                let matches_2d_transform = components.iter().any(|comp| {
                    matches_transform_component_with(comp, &parsed_val, is_any_2d_transform_fn)
                });
                if matches_2d_transform
                    && value_contains_transform_kind(&parsed_val, is_s03_2d_transform_fn)
                {
                    return Err(CapabilityError::new(
                        format!("{target} (syntax: {syntax_str:?}, initial-value: {raw_init})"),
                        CapabilityStatus::Deferred {
                            step: "S03",
                            reason: "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                            suggestion: Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                        },
                    ));
                }
                return Err(CapabilityError::new(
                    format!("{target} (syntax: {syntax_str:?}, initial-value: {raw_init})"),
                    CapabilityStatus::Unsupported {
                        reason: "`@property initial-value` does not match the declared `syntax`",
                        suggestion: "ensure `initial-value` conforms to one of the types listed in `syntax`",
                    },
                ));
            }
            Ok(())
        }
    }
}

/// 检测记号流中是否含仅依赖本元素 `font-size` 的字体相对长度单位（`em`/`ex`/`ch`/`cap`/`ic`）。
pub(crate) fn contains_font_relative_unit(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(|t| {
        matches!(
            &t.token,
            CssToken::Dimension { unit, .. }
                if matches!(
                    unit.to_ascii_lowercase().as_str(),
                    "em" | "ex" | "ch" | "cap" | "ic"
                )
        )
    })
}

/// 检测记号流中是否含依赖本元素计算 `line-height` 的 `lh` 单位。
pub(crate) fn contains_lh_unit(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(|t| {
        matches!(
            &t.token,
            CssToken::Dimension { unit, .. } if unit.eq_ignore_ascii_case("lh")
        )
    })
}

/// 检测记号流中是否含依赖根元素计算 `line-height` 的 `rlh` 单位。
pub(crate) fn contains_rlh_unit(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(|t| {
        matches!(
            &t.token,
            CssToken::Dimension { unit, .. } if unit.eq_ignore_ascii_case("rlh")
        )
    })
}

/// 检测记号流中是否包含 `light-dark(` 函数调用。
pub(crate) fn contains_light_dark_fn(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(
        |t| matches!(&t.token, CssToken::Function(name) if name.eq_ignore_ascii_case("light-dark")),
    )
}

/// 检查 CSS 值 AST 中是否引用了 `currentColor`（用于已注册 `<color>` 保持关键字延迟至消费处求值）。
pub(crate) fn css_value_contains_current_color(val: &CssValue) -> bool {
    match val {
        CssValue::Color(CssColor::CurrentColor) => true,
        CssValue::Ident(s) => s.eq_ignore_ascii_case("currentcolor"),
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            css_value_contains_current_color(r)
                || css_value_contains_current_color(g)
                || css_value_contains_current_color(b)
                || alpha
                    .as_deref()
                    .is_some_and(css_value_contains_current_color)
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha }) => {
            css_value_contains_current_color(h)
                || css_value_contains_current_color(s)
                || css_value_contains_current_color(l)
                || alpha
                    .as_deref()
                    .is_some_and(css_value_contains_current_color)
        }
        CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
            css_value_contains_current_color(l)
                || css_value_contains_current_color(c)
                || css_value_contains_current_color(h)
                || alpha
                    .as_deref()
                    .is_some_and(css_value_contains_current_color)
        }
        CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
            css_value_contains_current_color(&left.color)
                || css_value_contains_current_color(&right.color)
        }
        CssValue::Function { args, .. } | CssValue::List { items: args, .. } => {
            args.iter().any(css_value_contains_current_color)
        }
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            css_value_contains_current_color(inner)
        }
        _ => false,
    }
}

/// 递归折叠颜色 AST 中的全部 `light-dark(a, b)` 为生效配色方案分支（同时校验双分支合法），
/// 使 `color-mix(in srgb, light-dark(white, black) 50%, currentColor)` 在保留 `currentcolor`
/// 的同时于声明元素处锁定 `light-dark()` 结果。
fn collapse_light_dark_ast(val: &CssValue, color_ctx: &ColorEvalCtx) -> Option<CssValue> {
    match val {
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("light-dark") => {
            let pair: Vec<&CssValue> = match args.as_slice() {
                [
                    CssValue::List {
                        separator: ListSeparator::Comma,
                        items,
                    },
                ] => items.iter().collect(),
                other => other.iter().collect(),
            };
            if pair.len() != 2 {
                return None;
            }
            eval_css_color(pair[0], color_ctx)?;
            eval_css_color(pair[1], color_ctx)?;
            let chosen = match color_ctx.used_color_scheme {
                ColorSchemePref::Light => pair[0],
                ColorSchemePref::Dark => pair[1],
            };
            collapse_light_dark_ast(chosen, color_ctx)
        }
        CssValue::Color(CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        }) => Some(CssValue::Color(CssColor::ColorMix {
            space: *space,
            hue_method: *hue_method,
            left: Box::new(ColorMixStop {
                color: collapse_light_dark_ast(&left.color, color_ctx)?,
                percentage: left.percentage.clone(),
            }),
            right: Box::new(ColorMixStop {
                color: collapse_light_dark_ast(&right.color, color_ctx)?,
                percentage: right.percentage.clone(),
            }),
        })),
        CssValue::Function { name, args } => {
            let mut next = Vec::with_capacity(args.len());
            for a in args {
                next.push(collapse_light_dark_ast(a, color_ctx)?);
            }
            Some(CssValue::Function {
                name: name.clone(),
                args: next,
            })
        }
        CssValue::List { separator, items } => {
            let mut next = Vec::with_capacity(items.len());
            for item in items {
                next.push(collapse_light_dark_ast(item, color_ctx)?);
            }
            Some(CssValue::List {
                separator: *separator,
                items: next,
            })
        }
        CssValue::ParenBlock(inner) => Some(CssValue::ParenBlock(Box::new(
            collapse_light_dark_ast(inner, color_ctx)?,
        ))),
        CssValue::BracketBlock(inner) => Some(CssValue::BracketBlock(Box::new(
            collapse_light_dark_ast(inner, color_ctx)?,
        ))),
        other => Some(other.clone()),
    }
}

fn format_color_preserving_current_color(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if !css_value_contains_current_color(val) {
        return Some(eval_css_color(val, color_ctx)?.to_css_string());
    }
    match val {
        CssValue::Color(CssColor::CurrentColor) => Some("currentcolor".to_owned()),
        CssValue::Ident(s) if s.eq_ignore_ascii_case("currentcolor") => {
            Some("currentcolor".to_owned())
        }
        CssValue::Color(CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        }) => {
            let space_name = color_space_css_name(*space);
            let hue_suffix = match hue_method {
                None | Some(HueInterpolationMethod::Shorter) => "",
                Some(HueInterpolationMethod::Longer) => " longer hue",
                Some(HueInterpolationMethod::Increasing) => " increasing hue",
                Some(HueInterpolationMethod::Decreasing) => " decreasing hue",
            };
            let format_stop = |stop: &ColorMixStop| -> Option<String> {
                let c = format_color_preserving_current_color(&stop.color, color_ctx)?;
                if let Some(ref pct) = stop.percentage {
                    Some(format!("{c} {}", serialize_css_value_raw(pct)))
                } else {
                    Some(c)
                }
            };
            let l_str = format_stop(left)?;
            let r_str = format_stop(right)?;
            Some(format!(
                "color-mix(in {space_name}{hue_suffix}, {l_str}, {r_str})"
            ))
        }
        _ => Some(serialize_css_value_raw(val)),
    }
}

fn format_transform_value_with_lengths(val: &CssValue, calc: &CalcContext) -> Option<String> {
    let funcs: &[CssValue] = match val {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut parts = Vec::with_capacity(funcs.len());
    for f in funcs {
        let CssValue::Function { name, args } = f else {
            return None;
        };
        let raw_args: Vec<&CssValue> = match args.as_slice() {
            [
                CssValue::List {
                    separator: ListSeparator::Comma,
                    items,
                },
            ] => items.iter().collect(),
            other => other.iter().collect(),
        };
        let mut fmt_args = Vec::with_capacity(raw_args.len());
        for arg in raw_args {
            let formatted = match arg {
                CssValue::Dimension { .. } | CssValue::Calc(_) => match eval_css_qty(arg, calc) {
                    Some(EvalQty::Px(px)) => format_css_px(px),
                    Some(EvalQty::Deg(d)) => format!("{}deg", format_css_number(d)),
                    Some(EvalQty::Percent(p)) => format!("{}%", format_css_number(p)),
                    Some(EvalQty::PxPercent { px, pct }) => {
                        if px.abs() < 1e-9 {
                            format!("{}%", format_css_number(pct))
                        } else {
                            format_length_percentage(LengthPercentage::Calc {
                                percent: FixedPercent::from_f64_percent(pct),
                                px: FixedPx::from_f64_px(px),
                            })
                        }
                    }
                    Some(EvalQty::DeferredMath(node)) => node.to_css_string(),
                    Some(EvalQty::Number(n)) => format_css_number(n),
                    _ => serialize_css_value_raw(arg),
                },
                other => serialize_css_value_raw(other),
            };
            fmt_args.push(formatted);
        }
        parts.push(format!("{name}({})", fmt_args.join(", ")));
    }
    Some(parts.join(" "))
}

/// 判定原始文本是否为单个严格 `<integer>` 记号（拒绝 `1.0`、`1e2` 等非整数词法）。
pub(crate) fn is_strict_integer_raw(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    let mut non_ws = tokens
        .iter()
        .filter(|t| !matches!(t.token, CssToken::Whitespace));
    let Some(first) = non_ws.next() else {
        return false;
    };
    if non_ws.next().is_some() {
        return false;
    }
    matches!(first.token, CssToken::Number { is_int: true, .. })
}

/// 校验并规范化已注册 `@property` 的运行时计算值（支持 `+`/`#` 乘法器逐项绝对化、`calc(% + em)`
/// 绝对化与 `<color>` 下 `currentColor` 保留）。
pub(crate) fn validate_syntax_value(
    syntax: &PropertySyntax,
    raw: &str,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if *syntax == PropertySyntax::Universal {
        return Some(raw.to_owned());
    }
    let val = reparse_substituted_value("--p", raw)?;
    if !matches_public_syntax_runtime(syntax, &val, raw) {
        return None;
    }
    format_validated_syntax_value(syntax, &val, raw, calc, color_ctx)
}

fn format_validated_syntax_value(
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
            EvalQty::Percent(p) => Some(format!("{}%", format_css_number(p))),
            _ => None,
        },
        PropertySyntax::LengthPercentage => {
            let is_calc = matches!(val, CssValue::Calc(_));
            match eval_css_qty(val, calc)? {
                EvalQty::Px(px) => Some(format_css_px(px)),
                EvalQty::Number(0.0) if !is_calc => Some("0px".to_owned()),
                EvalQty::Percent(p) => Some(format!("{}%", format_css_number(p))),
                EvalQty::PxPercent { px, pct } => {
                    if px.abs() < 1e-9 {
                        Some(format!("{}%", format_css_number(pct)))
                    } else {
                        Some(format_length_percentage(LengthPercentage::Calc {
                            percent: FixedPercent::from_f64_percent(pct),
                            px: FixedPx::from_f64_px(px),
                        }))
                    }
                }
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
                Some((*n as i64).to_string())
            }
            CssValue::Calc(_) => {
                let n = eval_css_qty(val, calc)?.to_number()?;
                Some(css_saturate_i32(n).to_string())
            }
            _ => None,
        },
        PropertySyntax::Angle => {
            let d = eval_angle_deg(val, calc, false)?;
            Some(format!("{}deg", format_css_number(d.to_f64_deg())))
        }
        PropertySyntax::Time => {
            let ms = eval_time_ms(val, calc)?;
            Some(format!(
                "{}s",
                format_css_number(f64::from(ms.millis()) / 1000.0)
            ))
        }
        PropertySyntax::Union(branches) => branches.iter().find_map(|b| {
            if matches_public_syntax_runtime(b, val, raw) {
                format_validated_syntax_value(b, val, raw, calc, color_ctx)
            } else {
                None
            }
        }),
        PropertySyntax::Multiplier(inner, sep) => {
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
            let mut formatted = Vec::with_capacity(items.len());
            for item in items {
                let item_raw = serialize_css_value_raw(item);
                formatted.push(format_validated_syntax_value(
                    inner, item, &item_raw, calc, color_ctx,
                )?);
            }
            let joiner = if *sep == '#' { ", " } else { " " };
            Some(formatted.join(joiner))
        }
        PropertySyntax::TransformFunction | PropertySyntax::TransformList => {
            format_transform_value_with_lengths(val, calc).or_else(|| Some(raw.trim().to_owned()))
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
        PropertySyntax::CustomIdent
        | PropertySyntax::StringVal
        | PropertySyntax::Url
        | PropertySyntax::Image
        | PropertySyntax::Ident(_) => Some(raw.trim().to_owned()),
    }
}

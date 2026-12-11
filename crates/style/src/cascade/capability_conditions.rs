//! S01 能力矩阵的 `@media`、`@container`、`@starting-style` 与 `@property` 规则条件及注册校验。

use zenui_css::at_rule::{ContainerFeature, MediaFeature, PropertyRule};
use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::parser::RuleCondition;
use zenui_css::value::{CalcExpr, CssColor, CssValue, ListSeparator, Unit, parse_value};

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{
    CalcExpected, as_ident_lower, check_calc_type, is_angle_value, is_color_value,
    is_finite_calc_expected, is_finite_number, is_length_percentage, is_length_value,
    is_non_negative_length_value, is_number_or_percentage, is_static_length_value,
    top_level_numbers_are_integers, value_contains_var,
};
use super::capability_images::{is_image_value, is_url_value};
use super::capability_values::as_custom_ident_lower;
use super::property::PropertyId;

pub(super) fn check_rule_condition(cond: &RuleCondition) -> Result<(), CapabilityError> {
    match cond {
        RuleCondition::StartingStyle => Err(CapabilityError::new(
            "@starting-style",
            CapabilityStatus::Deferred {
                step: "S06",
                reason: "`@starting-style` entry transitions land in step S06",
                suggestion: None,
            },
        )),
        RuleCondition::Media(list) => {
            for query in &list.queries {
                for feat in &query.features {
                    match feat {
                        MediaFeature::Width { value, .. } | MediaFeature::Height { value, .. } => {
                            if !is_static_length_value(value) {
                                return Err(CapabilityError::new(
                                    "@media",
                                    CapabilityStatus::Unsupported {
                                        reason: "`@media` width/height conditions require a static CSS length (no `var()`)",
                                        suggestion: "use a static length such as `48rem`, `640px`, or `calc(...)`",
                                    },
                                ));
                            }
                        }
                        MediaFeature::Orientation(v)
                            if !matches!(
                                v.to_ascii_lowercase().as_str(),
                                "portrait" | "landscape"
                            ) =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (orientation: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`orientation` only accepts `portrait` or `landscape`",
                                    suggestion: "use `(orientation: portrait)` or `(orientation: landscape)`",
                                },
                            ));
                        }
                        MediaFeature::PrefersColorScheme(v)
                            if !matches!(v.to_ascii_lowercase().as_str(), "light" | "dark") =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (prefers-color-scheme: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`prefers-color-scheme` only accepts `light` or `dark`",
                                    suggestion: "use `(prefers-color-scheme: light)` or `(prefers-color-scheme: dark)`",
                                },
                            ));
                        }
                        MediaFeature::PrefersReducedMotion(v)
                            if !matches!(
                                v.to_ascii_lowercase().as_str(),
                                "no-preference" | "reduce"
                            ) =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (prefers-reduced-motion: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`prefers-reduced-motion` only accepts `no-preference` or `reduce`",
                                    suggestion: "use `(prefers-reduced-motion: reduce)` or `(prefers-reduced-motion: no-preference)`",
                                },
                            ));
                        }
                        MediaFeature::PrefersContrast(v)
                            if !matches!(
                                v.to_ascii_lowercase().as_str(),
                                "no-preference" | "more" | "less" | "custom"
                            ) =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (prefers-contrast: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`prefers-contrast` only accepts `no-preference`, `more`, `less`, or `custom`",
                                    suggestion: "use `(prefers-contrast: more)` or `(prefers-contrast: less)`",
                                },
                            ));
                        }
                        MediaFeature::ForcedColors(v)
                            if !matches!(v.to_ascii_lowercase().as_str(), "none" | "active") =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (forced-colors: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`forced-colors` only accepts `none` or `active`",
                                    suggestion: "use `(forced-colors: active)` or `(forced-colors: none)`",
                                },
                            ));
                        }
                        MediaFeature::Pointer(v) | MediaFeature::AnyPointer(v)
                            if !matches!(
                                v.to_ascii_lowercase().as_str(),
                                "none" | "coarse" | "fine"
                            ) =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (pointer: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`pointer`/`any-pointer` only accept `none`, `coarse`, or `fine`",
                                    suggestion: "use `none`, `coarse`, or `fine`",
                                },
                            ));
                        }
                        MediaFeature::Hover(v) | MediaFeature::AnyHover(v)
                            if !matches!(v.to_ascii_lowercase().as_str(), "none" | "hover") =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (hover: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`hover`/`any-hover` only accept `none` or `hover`",
                                    suggestion: "use `(hover: hover)` or `(hover: none)`",
                                },
                            ));
                        }
                        MediaFeature::Other { name, .. } => {
                            return Err(CapabilityError::new(
                                format!("@media ({name})"),
                                CapabilityStatus::Unsupported {
                                    reason: "unsupported `@media` feature in ZenUI",
                                    suggestion: "use supported width/height, color-scheme, reduced-motion, contrast, forced-colors, orientation, or pointer queries",
                                },
                            ));
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        }
        RuleCondition::Container(cq) => {
            if let Some(name) = &cq.name
                && matches!(
                    name.to_ascii_lowercase().as_str(),
                    "none"
                        | "and"
                        | "or"
                        | "not"
                        | "default"
                        | "initial"
                        | "inherit"
                        | "unset"
                        | "revert"
                        | "revert-layer"
                )
            {
                return Err(CapabilityError::new(
                    format!("@container {name}"),
                    CapabilityStatus::Unsupported {
                        reason: "reserved keyword cannot be used as an `@container` query name",
                        suggestion: "choose a valid container identifier such as `card` or `sidebar`",
                    },
                ));
            }
            if cq.condition.is_none() {
                return Err(CapabilityError::new(
                    "@container",
                    CapabilityStatus::Unsupported {
                        reason: "name-only `@container` queries require a size condition in S01",
                        suggestion: "add a size condition such as `@container sidebar (width >= 30rem)`",
                    },
                ));
            }
            for feat in &cq.features {
                match feat {
                    ContainerFeature::InlineSize { value, .. }
                    | ContainerFeature::BlockSize { value, .. } => {
                        if !is_static_length_value(value) {
                            return Err(CapabilityError::new(
                                "@container",
                                CapabilityStatus::Unsupported {
                                    reason: "`@container` size conditions require a static CSS length (no `var()`)",
                                    suggestion: "use a static length such as `30rem`, `480px`, or `calc(...)`",
                                },
                            ));
                        }
                    }
                    ContainerFeature::Other(name) => {
                        return Err(CapabilityError::new(
                            format!("@container {name}(…)"),
                            CapabilityStatus::Unsupported {
                                reason: "unsupported `@container` query function in ZenUI",
                                suggestion: "use inline-size or block-size range conditions",
                            },
                        ));
                    }
                }
            }
            Ok(())
        }
        RuleCondition::Supports(_) => Ok(()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SyntaxMultiplier {
    Single,
    Plus,
    Hash,
}

#[derive(Clone, PartialEq, Eq)]
enum SyntaxDataType {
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

struct SyntaxComponent {
    data_type: SyntaxDataType,
    multiplier: SyntaxMultiplier,
}

enum ParsedPropertySyntax {
    Universal,
    Components(Vec<SyntaxComponent>),
}

/// 按 CSS Properties & Values API Level 1 解析 `@property` `syntax` 描述串。
fn parse_property_syntax(raw: &str) -> Option<ParsedPropertySyntax> {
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

fn calc_has_relative_length_unit(expr: &CalcExpr) -> bool {
    match expr {
        CalcExpr::Dimension { unit, .. } => {
            !is_absolute_length_unit(unit)
                && !matches!(
                    unit,
                    Unit::Deg | Unit::Rad | Unit::Grad | Unit::Turn | Unit::S | Unit::Ms
                )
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

/// 检查 `@property initial-value` 是否计算独立（禁止 `var()`、CSS 全局关键字及字号/视口/容器相对长度单位）。
fn is_computationally_independent(val: &CssValue) -> bool {
    if value_contains_var(val) {
        return false;
    }
    match val {
        CssValue::Wide(_) => false,
        CssValue::Dimension { unit, .. } => {
            is_absolute_length_unit(unit)
                || matches!(
                    unit,
                    Unit::Deg | Unit::Rad | Unit::Grad | Unit::Turn | Unit::S | Unit::Ms
                )
                || matches!(
                    unit,
                    Unit::Other(u) if matches!(
                        u.to_ascii_lowercase().as_str(),
                        "dpi" | "dpcm" | "dppx" | "x"
                    )
                )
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

/// 判定 CSS Transform 函数是否属于 S01 2D 能力子集（`translate`/`scale`/`rotate`）。
fn is_s01_2d_transform_fn(v: &CssValue) -> bool {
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

/// 判定是否为 3D 变换函数（不在 ZenUI 2D 绘制变换模型内）。
fn is_3d_transform_fn(v: &CssValue) -> bool {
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

/// 判定是否为延后到 S03 的 2D `skew` / `matrix` 变换函数。
fn is_s03_2d_transform_fn(v: &CssValue) -> bool {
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

fn is_any_2d_transform_fn(v: &CssValue) -> bool {
    is_s01_2d_transform_fn(v) || is_s03_2d_transform_fn(v)
}

fn is_any_transform_fn(v: &CssValue) -> bool {
    is_any_2d_transform_fn(v) || is_3d_transform_fn(v)
}

fn value_contains_transform_kind(v: &CssValue, pred: fn(&CssValue) -> bool) -> bool {
    match v {
        CssValue::List { items, .. } => items
            .iter()
            .any(|item| value_contains_transform_kind(item, pred)),
        other => pred(other),
    }
}

/// 按 CSS Properties & Values Level 1 对字面 `<custom-ident>` 执行码点级大小写敏感匹配，
/// 直接校验原始词法流，避免 `parse_value` 对命名色/`currentColor`/系统色的小写归一化破坏匹配语义。
fn matches_literal_ident_component(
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

/// 校验通用语法 `syntax: "*"` 的 `initial-value` 词法合法性：
/// 必须可词法化、分隔符配对平衡、不含顶层 `;`、不含上下文相关函数（`var()`/`env()`/`attr()`/`if()`）
/// 且顶层非 CSS-wide 关键字。
/// 按 CSS Properties & Values 1，通用语法以原始 token 流存储而不触发长度/字体计算，
/// 因此 `1em` / `calc(1em + 1px)` 在 `syntax: "*"` 下属于计算独立（与 Chrome 一致）。
fn is_valid_universal_initial_value(raw_init: &str) -> bool {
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

fn matches_single_syntax_type(dt: &SyntaxDataType, v: &CssValue) -> bool {
    match dt {
        SyntaxDataType::Length => match v {
            CssValue::Dimension { value, unit } => {
                value.is_finite() && is_absolute_length_unit(unit)
            }
            CssValue::Number(n) => *n == 0.0,
            CssValue::Calc(expr) => {
                !calc_has_relative_length_unit(expr)
                    && check_calc_type(expr, CalcExpected::Length, false)
            }
            _ => false,
        },
        SyntaxDataType::Percentage => match v {
            CssValue::Percentage(p) => p.is_finite(),
            CssValue::Calc(expr) => is_finite_calc_expected(expr, CalcExpected::Percentage),
            _ => false,
        },
        SyntaxDataType::LengthPercentage => {
            matches_single_syntax_type(&SyntaxDataType::Length, v)
                || matches_single_syntax_type(&SyntaxDataType::Percentage, v)
                || matches!(
                    v,
                    CssValue::Calc(expr)
                        if !calc_has_relative_length_unit(expr)
                            && check_calc_type(expr, CalcExpected::LengthPercentage, false)
                )
        }
        SyntaxDataType::Number => match v {
            CssValue::Number(n) => n.is_finite(),
            CssValue::Calc(expr) => is_finite_calc_expected(expr, CalcExpected::Number),
            _ => false,
        },
        SyntaxDataType::Integer => match v {
            CssValue::Number(n) => n.is_finite() && n.fract() == 0.0,
            CssValue::Calc(expr) => is_finite_calc_expected(expr, CalcExpected::Number),
            _ => false,
        },
        SyntaxDataType::Angle => match v {
            CssValue::Dimension { value, unit } => {
                value.is_finite() && matches!(unit, Unit::Deg | Unit::Rad | Unit::Grad | Unit::Turn)
            }
            CssValue::Calc(expr) => is_finite_calc_expected(expr, CalcExpected::Angle),
            _ => false,
        },
        SyntaxDataType::Time => match v {
            CssValue::Dimension { value, unit } => {
                value.is_finite() && matches!(unit, Unit::S | Unit::Ms)
            }
            CssValue::Calc(expr) => is_finite_calc_expected(expr, CalcExpected::Time),
            _ => false,
        },
        SyntaxDataType::Resolution => matches!(
            v,
            CssValue::Dimension { value, unit: Unit::Other(u) }
                if value.is_finite()
                    && *value >= 0.0
                    && matches!(u.to_ascii_lowercase().as_str(), "dpi" | "dpcm" | "dppx" | "x")
        ),
        SyntaxDataType::Color => is_color_value(v),
        SyntaxDataType::Url => is_url_value(v),
        SyntaxDataType::Image => is_image_value(v),
        SyntaxDataType::TransformFunction => is_s01_2d_transform_fn(v),
        SyntaxDataType::TransformList => match v {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => !items.is_empty() && items.iter().all(is_s01_2d_transform_fn),
            other => is_s01_2d_transform_fn(other),
        },
        SyntaxDataType::String => matches!(v, CssValue::String(_)),
        SyntaxDataType::CustomIdent => {
            as_custom_ident_lower(v).is_some_and(|ident| ident != "default")
        }
        SyntaxDataType::LiteralIdent(_) => false,
    }
}

fn matches_syntax_component(comp: &SyntaxComponent, val: &CssValue, raw: &str) -> bool {
    if let SyntaxDataType::LiteralIdent(expected) = &comp.data_type {
        return matches_literal_ident_component(expected, comp.multiplier, raw);
    }
    if matches!(comp.data_type, SyntaxDataType::Integer) && !top_level_numbers_are_integers(raw) {
        return false;
    }
    match comp.multiplier {
        SyntaxMultiplier::Single => matches_single_syntax_type(&comp.data_type, val),
        SyntaxMultiplier::Plus => match val {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => {
                !items.is_empty()
                    && items
                        .iter()
                        .all(|item| matches_single_syntax_type(&comp.data_type, item))
            }
            CssValue::List {
                separator: ListSeparator::Comma,
                ..
            }
            | CssValue::Empty => false,
            other => matches_single_syntax_type(&comp.data_type, other),
        },
        SyntaxMultiplier::Hash => match val {
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } => {
                !items.is_empty()
                    && items
                        .iter()
                        .all(|item| matches_single_syntax_type(&comp.data_type, item))
            }
            CssValue::Empty => false,
            other => matches_single_syntax_type(&comp.data_type, other),
        },
    }
}

/// 按 CSS Properties & Values API Level 1 校验 `@property` 的 `syntax`、`inherits` 与 `initial-value`。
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
            // 通用 `syntax: "*"` 按 CSS Properties & Values 1 与阶段分离契约在解析期仅检验记号流平衡性与无 `var()`/CSS-wide 关键字；
            // 具体属性代入后的值域准入与 IACVT 判定归属 resolve 阶段。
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
                        reason: "`@property initial-value` must be computationally independent (no `var()`, CSS-wide keywords, or font/viewport-relative units)",
                        suggestion: "use an absolute length (e.g. `0px`), color, percentage, number, or keyword",
                    },
                ));
            }
            if !components
                .iter()
                .any(|comp| matches_syntax_component(comp, &parsed_val, raw_init))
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

//! S01 能力矩阵的 `@media`、`@container`、`@starting-style` 与 `@property` 规则条件及注册校验。

use zenui_css::at_rule::{ContainerFeature, MediaFeature, PropertyRule};
use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::parser::RuleCondition;
use zenui_css::value::{CalcExpr, CssColor, CssValue, ListSeparator, Unit, parse_value};

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{
    CalcExpected, as_ident_lower, check_calc_type, is_angle_value, is_color_value,
    is_finite_calc_expected, is_finite_number, is_length_percentage, is_length_value,
    is_non_negative_length_percentage, is_non_negative_length_value, is_number_or_percentage,
    is_static_length_value, space_items, top_level_numbers_are_integers, value_contains_var,
};
use super::capability_paint::is_valid_position;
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
        CalcExpr::Number(_) | CalcExpr::Percentage(_) | CalcExpr::Var { .. } => false,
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

fn is_transform_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "translate" => (1..=2).contains(&args.len()) && args.iter().all(is_length_percentage),
        "translatex" | "translatey" => args.len() == 1 && is_length_percentage(&args[0]),
        "translatez" => args.len() == 1 && is_length_value(&args[0]),
        "translate3d" => {
            args.len() == 3
                && is_length_percentage(&args[0])
                && is_length_percentage(&args[1])
                && is_length_value(&args[2])
        }
        "scale" => (1..=2).contains(&args.len()) && args.iter().all(is_number_or_percentage),
        "scalex" | "scaley" | "scalez" => args.len() == 1 && is_number_or_percentage(&args[0]),
        "scale3d" => args.len() == 3 && args.iter().all(is_number_or_percentage),
        "rotate" | "rotatex" | "rotatey" | "rotatez" => {
            args.len() == 1 && is_transform_angle_arg(&args[0])
        }
        "rotate3d" => {
            args.len() == 4
                && args[..3].iter().all(is_finite_number)
                && is_transform_angle_arg(&args[3])
        }
        "skew" => (1..=2).contains(&args.len()) && args.iter().all(is_transform_angle_arg),
        "skewx" | "skewy" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        "matrix" => args.len() == 6 && args.iter().all(is_finite_number),
        "matrix3d" => args.len() == 16 && args.iter().all(is_finite_number),
        "perspective" => {
            args.len() == 1
                && (as_ident_lower(&args[0]).as_deref() == Some("none")
                    || is_non_negative_length_value(&args[0]))
        }
        _ => false,
    }
}

fn is_url_value(v: &CssValue) -> bool {
    matches!(v, CssValue::Function { name, .. } if name.eq_ignore_ascii_case("url"))
}

fn is_resolution_value(v: &CssValue) -> bool {
    matches!(
        v,
        CssValue::Dimension { value, unit: Unit::Other(u) }
            if value.is_finite()
                && *value >= 0.0
                && matches!(u.to_ascii_lowercase().as_str(), "dpi" | "dpcm" | "dppx" | "x")
    )
}

fn is_angle_percentage(v: &CssValue) -> bool {
    is_transform_angle_arg(v)
        || matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(
            v,
            CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::AnglePercentage)
        )
}

fn is_gradient_color_space_tail(items: &[CssValue]) -> bool {
    match items {
        [in_kw, space] if as_ident_lower(in_kw).as_deref() == Some("in") => as_ident_lower(space)
            .as_deref()
            .is_some_and(|s| zenui_css::value::ColorSpace::from_css(s).is_some()),
        [in_kw, space, method, hue_kw]
            if as_ident_lower(in_kw).as_deref() == Some("in")
                && as_ident_lower(hue_kw).as_deref() == Some("hue") =>
        {
            as_ident_lower(space)
                .as_deref()
                .and_then(zenui_css::value::ColorSpace::from_css)
                .is_some_and(|cs| cs.is_polar())
                && as_ident_lower(method).as_deref().is_some_and(|m| {
                    zenui_css::value::HueInterpolationMethod::from_css(m).is_some()
                })
        }
        _ => false,
    }
}

/// 从渐变前奏的首部或尾部剥离可选的 `in <color-space> [<hue-interpolation> hue]`（遵循 CSS Images 4 的 `||` 文法）。
///
/// 返回 `(has_color_space, remaining_items)`；若 `in` 位于非法位置、重复出现或色域/色相插值不合法则返回 `None`。
fn strip_gradient_color_space(items: &[CssValue]) -> Option<(bool, &[CssValue])> {
    if items
        .first()
        .is_some_and(|it| as_ident_lower(it).as_deref() == Some("in"))
    {
        let rest = if items.len() >= 4 && is_gradient_color_space_tail(&items[..4]) {
            &items[4..]
        } else if items.len() >= 2 && is_gradient_color_space_tail(&items[..2]) {
            &items[2..]
        } else {
            return None;
        };
        if rest
            .iter()
            .any(|it| as_ident_lower(it).as_deref() == Some("in"))
        {
            return None;
        }
        return Some((true, rest));
    }
    let Some(in_idx) = items
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("in"))
    else {
        return Some((false, items));
    };
    is_gradient_color_space_tail(&items[in_idx..]).then_some((true, &items[..in_idx]))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GradientStopKind {
    ColorStop,
    Hint,
    Invalid,
}

fn classify_gradient_stop(v: &CssValue, angular: bool) -> GradientStopKind {
    let Some(items) = space_items(v) else {
        return GradientStopKind::Invalid;
    };
    let is_pos = |p: &CssValue| {
        if angular {
            is_angle_percentage(p)
        } else {
            is_length_percentage(p)
        }
    };
    match items {
        [only] if is_color_value(only) => GradientStopKind::ColorStop,
        [only] if is_pos(only) => GradientStopKind::Hint,
        [c, p1] if is_color_value(c) && is_pos(p1) => GradientStopKind::ColorStop,
        [c, p1, p2] if is_color_value(c) && is_pos(p1) && is_pos(p2) => GradientStopKind::ColorStop,
        _ => GradientStopKind::Invalid,
    }
}

fn is_valid_linear_gradient_prelude(v: &CssValue) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let Some((has_space, dir_items)) = strip_gradient_color_space(items) else {
        return false;
    };
    match dir_items {
        [] => has_space,
        [ang] => is_transform_angle_arg(ang),
        [to_kw, side] if as_ident_lower(to_kw).as_deref() == Some("to") => matches!(
            as_ident_lower(side).as_deref(),
            Some("top" | "bottom" | "left" | "right")
        ),
        [to_kw, s1, s2] if as_ident_lower(to_kw).as_deref() == Some("to") => {
            let horiz =
                |s: &CssValue| matches!(as_ident_lower(s).as_deref(), Some("left" | "right"));
            let vert =
                |s: &CssValue| matches!(as_ident_lower(s).as_deref(), Some("top" | "bottom"));
            (horiz(s1) && vert(s2)) || (vert(s1) && horiz(s2))
        }
        _ => false,
    }
}

fn is_radial_extent(v: &CssValue) -> bool {
    matches!(
        as_ident_lower(v).as_deref(),
        Some("closest-side" | "farthest-side" | "closest-corner" | "farthest-corner")
    )
}

fn is_valid_radial_shape_and_size(items: &[CssValue]) -> bool {
    let as_shape = |v: &CssValue| match as_ident_lower(v).as_deref() {
        Some("circle") => Some("circle"),
        Some("ellipse") => Some("ellipse"),
        _ => None,
    };
    let (shape, size) = if let Some(s) = items.first().and_then(as_shape) {
        (Some(s), &items[1..])
    } else if let Some(s) = items.last().and_then(as_shape) {
        (Some(s), &items[..items.len() - 1])
    } else {
        (None, items)
    };
    match (shape, size) {
        (Some("circle"), []) => true,
        (Some("circle"), [s]) => is_radial_extent(s) || is_non_negative_length_value(s),
        (Some("ellipse"), []) => true,
        (Some("ellipse"), [s]) => is_radial_extent(s),
        (Some("ellipse"), [a, b]) => {
            is_non_negative_length_percentage(a) && is_non_negative_length_percentage(b)
        }
        (None, [s]) => is_radial_extent(s) || is_non_negative_length_value(s),
        (None, [a, b]) => {
            is_non_negative_length_percentage(a) && is_non_negative_length_percentage(b)
        }
        _ => false,
    }
}

fn is_valid_gradient_position(pos: &[CssValue]) -> bool {
    if pos.is_empty() {
        return false;
    }
    let refs: Vec<&CssValue> = pos.iter().collect();
    is_valid_position(&refs, false)
}

fn is_valid_radial_gradient_prelude(v: &CssValue) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let Some((has_space, head)) = strip_gradient_color_space(items) else {
        return false;
    };
    let at_idx = head
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("at"));
    let (shape_part, pos_part) = match at_idx {
        Some(idx) => (&head[..idx], Some(&head[idx + 1..])),
        None => (head, None),
    };
    if let Some(pos) = pos_part
        && !is_valid_gradient_position(pos)
    {
        return false;
    }
    if shape_part.is_empty() {
        return has_space || pos_part.is_some();
    }
    is_valid_radial_shape_and_size(shape_part)
}

fn is_valid_conic_gradient_prelude(v: &CssValue) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let Some((has_space, head)) = strip_gradient_color_space(items) else {
        return false;
    };
    let at_idx = head
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("at"));
    let (from_part, pos_part) = match at_idx {
        Some(idx) => (&head[..idx], Some(&head[idx + 1..])),
        None => (head, None),
    };
    if let Some(pos) = pos_part
        && !is_valid_gradient_position(pos)
    {
        return false;
    }
    match from_part {
        [] => has_space || pos_part.is_some(),
        [from_kw, ang] if as_ident_lower(from_kw).as_deref() == Some("from") => {
            is_transform_angle_arg(ang)
        }
        _ => false,
    }
}

fn is_valid_gradient_stops(stops: &[CssValue], angular: bool) -> bool {
    if stops.is_empty() {
        return false;
    }
    let mut prev_was_hint = false;
    for (idx, stop) in stops.iter().enumerate() {
        match classify_gradient_stop(stop, angular) {
            GradientStopKind::ColorStop => {
                prev_was_hint = false;
            }
            GradientStopKind::Hint => {
                // CSS Images 4 过渡提示必须夹在两个色标之间：禁止首项、末项或连续多个裸提示。
                if idx == 0 || idx + 1 == stops.len() || prev_was_hint {
                    return false;
                }
                prev_was_hint = true;
            }
            GradientStopKind::Invalid => return false,
        }
    }
    true
}

fn is_valid_image_set_option(opt: &CssValue) -> bool {
    let Some(items) = space_items(opt) else {
        return false;
    };
    let Some((src, rest)) = items.split_first() else {
        return false;
    };
    let src_ok =
        is_url_value(src) || matches!(src, CssValue::String(_)) || is_gradient_image_value(src);
    if !src_ok || rest.len() > 2 {
        return false;
    }
    let mut saw_res = false;
    let mut saw_type = false;
    for extra in rest {
        if is_resolution_value(extra) && !saw_res {
            saw_res = true;
        } else if matches!(
            extra,
            CssValue::Function { name, args }
                if name.eq_ignore_ascii_case("type")
                    && matches!(args.as_slice(), [CssValue::String(_)])
        ) && !saw_type
        {
            saw_type = true;
        } else {
            return false;
        }
    }
    true
}

fn is_gradient_image_value(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    if args.is_empty() {
        return false;
    }
    match name.to_ascii_lowercase().as_str() {
        "linear-gradient" | "repeating-linear-gradient" => {
            if args.len() >= 2 && is_valid_linear_gradient_prelude(&args[0]) {
                is_valid_gradient_stops(&args[1..], false)
            } else {
                is_valid_gradient_stops(args, false)
            }
        }
        "radial-gradient" | "repeating-radial-gradient" => {
            if args.len() >= 2 && is_valid_radial_gradient_prelude(&args[0]) {
                is_valid_gradient_stops(&args[1..], false)
            } else {
                is_valid_gradient_stops(args, false)
            }
        }
        "conic-gradient" | "repeating-conic-gradient" => {
            if args.len() >= 2 && is_valid_conic_gradient_prelude(&args[0]) {
                is_valid_gradient_stops(&args[1..], true)
            } else {
                is_valid_gradient_stops(args, true)
            }
        }
        _ => false,
    }
}

pub(super) fn is_image_value(v: &CssValue) -> bool {
    is_url_value(v)
        || is_gradient_image_value(v)
        || matches!(
            v,
            CssValue::Function { name, args }
                if name.eq_ignore_ascii_case("image-set")
                    && !args.is_empty()
                    && args.iter().all(is_valid_image_set_option)
        )
}

fn has_direct_top_level_var(v: &CssValue) -> bool {
    space_items(v).is_some_and(|items| items.iter().any(|it| matches!(it, CssValue::Var { .. })))
}

fn is_cross_fade_percentage(v: &CssValue) -> bool {
    matches!(v, CssValue::Percentage(p) if p.is_finite() && (0.0..=100.0).contains(p))
        || matches!(v, CssValue::Var { .. })
        || matches!(
            v,
            CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::Percentage)
        )
}

fn is_valid_cross_fade_arg(arg: &CssValue) -> bool {
    let Some(items) = space_items(arg) else {
        return false;
    };
    let is_src = |v: &CssValue| is_deferred_bg_image_value(v) || is_color_value(v);
    match items {
        [only] => is_src(only),
        [a, b] => {
            (is_src(a) && is_cross_fade_percentage(b)) || (is_cross_fade_percentage(a) && is_src(b))
        }
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GradientKind {
    Linear,
    Radial,
    Conic,
}

fn is_gradient_interpolation_keyword(v: &CssValue) -> bool {
    as_ident_lower(v).is_some_and(|kw| {
        kw == "in"
            || kw == "hue"
            || zenui_css::value::ColorSpace::from_css(&kw).is_some()
            || zenui_css::value::HueInterpolationMethod::from_css(&kw).is_some()
    })
}

fn is_gradient_stop_pos(v: &CssValue, kind: GradientKind) -> bool {
    match kind {
        GradientKind::Linear | GradientKind::Radial => is_length_percentage(v),
        GradientKind::Conic => is_angle_percentage(v),
    }
}

fn is_valid_var_gradient_prelude_token(v: &CssValue, kind: GradientKind) -> bool {
    if is_color_value(v) || is_gradient_stop_pos(v, kind) || is_gradient_interpolation_keyword(v) {
        return true;
    }
    match kind {
        GradientKind::Linear => {
            is_transform_angle_arg(v)
                || matches!(
                    as_ident_lower(v).as_deref(),
                    Some("to" | "top" | "bottom" | "left" | "right")
                )
        }
        GradientKind::Radial => matches!(
            as_ident_lower(v).as_deref(),
            Some(
                "circle"
                    | "ellipse"
                    | "closest-side"
                    | "farthest-side"
                    | "closest-corner"
                    | "farthest-corner"
                    | "at"
                    | "center"
                    | "top"
                    | "bottom"
                    | "left"
                    | "right"
            )
        ),
        GradientKind::Conic => {
            is_length_percentage(v)
                || matches!(
                    as_ident_lower(v).as_deref(),
                    Some("from" | "at" | "center" | "top" | "bottom" | "left" | "right")
                )
        }
    }
}

fn is_valid_var_gradient_first_token(v: &CssValue, kind: GradientKind) -> bool {
    if matches!(v, CssValue::Var { .. })
        || is_color_value(v)
        || as_ident_lower(v).as_deref() == Some("in")
    {
        return true;
    }
    match kind {
        GradientKind::Linear => {
            is_transform_angle_arg(v) || as_ident_lower(v).as_deref() == Some("to")
        }
        GradientKind::Radial => {
            is_non_negative_length_percentage(v)
                || matches!(
                    as_ident_lower(v).as_deref(),
                    Some(
                        "circle"
                            | "ellipse"
                            | "closest-side"
                            | "farthest-side"
                            | "closest-corner"
                            | "farthest-corner"
                            | "at"
                    )
                )
        }
        GradientKind::Conic => matches!(as_ident_lower(v).as_deref(), Some("from" | "at")),
    }
}

/// 校验含顶层 `var()` 的渐变参数段：
/// - 首段（`is_first == true`）要求首 token 可合法开启前奏或色标，且全部固定兄弟 token 均属于该渐变的前奏或色标词法；
/// - 后续色标段（`is_first == false`）按 `var()` 切分连续固定 token 片段，强制每段是合法
///   `<color-stop>`（`<color> <pos>{0,2}`）或 `<color-hint>`（`<pos>`）的子串，并禁止在
///   无前置色标或紧随过渡提示后以裸位置开头。
fn is_plausible_var_gradient_arg(
    arg: &CssValue,
    kind: GradientKind,
    is_first: bool,
    can_start_with_hint: bool,
) -> bool {
    let Some(items) = space_items(arg) else {
        return false;
    };
    if is_first {
        return items
            .first()
            .is_some_and(|first| is_valid_var_gradient_first_token(first, kind))
            && items.iter().all(|it| {
                matches!(it, CssValue::Var { .. }) || is_valid_var_gradient_prelude_token(it, kind)
            });
    }
    let is_pos = |v: &CssValue| is_gradient_stop_pos(v, kind);
    let mut idx = 0usize;
    let mut preceded_by_var = false;
    while idx < items.len() {
        if matches!(items[idx], CssValue::Var { .. }) {
            preceded_by_var = true;
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < items.len() && !matches!(items[idx], CssValue::Var { .. }) {
            idx += 1;
        }
        let run = &items[start..idx];
        let run_ok = match run {
            [a] if is_color_value(a) => true,
            [a] if is_pos(a) => preceded_by_var || can_start_with_hint,
            [a, b] if is_color_value(a) && is_pos(b) => true,
            [a, b] if is_pos(a) && is_pos(b) => preceded_by_var,
            [a, b, c] if is_color_value(a) && is_pos(b) && is_pos(c) => true,
            _ => false,
        };
        if !run_ok {
            return false;
        }
    }
    true
}

fn is_image_set_type_fn(v: &CssValue) -> bool {
    matches!(
        v,
        CssValue::Function { name, args }
            if name.eq_ignore_ascii_case("type")
                && matches!(args.as_slice(), [CssValue::String(_)])
    )
}

fn is_image_set_source_value(v: &CssValue) -> bool {
    if is_url_value(v) || matches!(v, CssValue::String(_)) {
        return true;
    }
    // CSS Images 4 禁止 `image-set()` 嵌套自身，允许静态/动态渐变与 `cross-fade()`。
    if matches!(
        v,
        CssValue::Function { name, .. } if name.eq_ignore_ascii_case("image-set")
    ) {
        return false;
    }
    is_deferred_bg_image_value(v)
}

/// 校验含顶层 `var()` 的 `image-set()` 选项：拒绝无效固定兄弟 token，并按 `var()` 切分连续
/// 固定片段，确保每个片段内源图像在前、`<resolution>` 与 `type(<string>)` 各至多一次且无首部无源修饰。
fn is_valid_var_image_set_option(arg: &CssValue) -> bool {
    let Some(items) = space_items(arg) else {
        return false;
    };
    let mut idx = 0usize;
    let mut preceded_by_var = false;
    while idx < items.len() {
        if matches!(items[idx], CssValue::Var { .. }) {
            preceded_by_var = true;
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < items.len() && !matches!(items[idx], CssValue::Var { .. }) {
            idx += 1;
        }
        let run = &items[start..idx];
        let mut saw_src = false;
        let mut saw_res = false;
        let mut saw_type = false;
        for (pos, tok) in run.iter().enumerate() {
            if is_image_set_source_value(tok) {
                if saw_src || saw_res || saw_type {
                    return false;
                }
                saw_src = true;
            } else if is_resolution_value(tok) {
                if saw_res || (!preceded_by_var && pos == 0) {
                    return false;
                }
                saw_res = true;
            } else if is_image_set_type_fn(tok) {
                if saw_type || (!preceded_by_var && pos == 0) {
                    return false;
                }
                saw_type = true;
            } else {
                return false;
            }
        }
    }
    true
}

/// 校验延后至 S03 的 `background` 图像函数：静态形式完全复用 [`is_image_value`]，
/// 仅在存在顶层直接 `var()` 时放行动态渐变/`image-set()`（同时校验 `var()` 兄弟 token 与
/// 色标/过渡提示顺序不变量）与合法 `cross-fade()`。
pub(super) fn is_deferred_bg_image_value(v: &CssValue) -> bool {
    if is_image_value(v) {
        return true;
    }
    let CssValue::Function { name, args } = v else {
        return false;
    };
    if args.is_empty() {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "linear-gradient"
        | "repeating-linear-gradient"
        | "radial-gradient"
        | "repeating-radial-gradient"
        | "conic-gradient"
        | "repeating-conic-gradient" => {
            if !args.iter().any(has_direct_top_level_var) {
                return false;
            }
            let kind = match lower.as_str() {
                "linear-gradient" | "repeating-linear-gradient" => GradientKind::Linear,
                "radial-gradient" | "repeating-radial-gradient" => GradientKind::Radial,
                _ => GradientKind::Conic,
            };
            let angular = kind == GradientKind::Conic;
            let valid_prelude = |arg: &CssValue| match kind {
                GradientKind::Linear => is_valid_linear_gradient_prelude(arg),
                GradientKind::Radial => is_valid_radial_gradient_prelude(arg),
                GradientKind::Conic => is_valid_conic_gradient_prelude(arg),
            };
            let mut has_stop = false;
            let mut prev_was_hint = false;
            for (idx, arg) in args.iter().enumerate() {
                if has_direct_top_level_var(arg) {
                    let can_start_with_hint = has_stop && !prev_was_hint;
                    if !is_plausible_var_gradient_arg(arg, kind, idx == 0, can_start_with_hint) {
                        return false;
                    }
                    has_stop = true;
                    prev_was_hint = false;
                    continue;
                }
                if idx == 0 && valid_prelude(arg) {
                    continue;
                }
                match classify_gradient_stop(arg, angular) {
                    GradientStopKind::ColorStop => {
                        has_stop = true;
                        prev_was_hint = false;
                    }
                    GradientStopKind::Hint => {
                        if !has_stop || prev_was_hint || idx + 1 == args.len() {
                            return false;
                        }
                        prev_was_hint = true;
                    }
                    GradientStopKind::Invalid => return false,
                }
            }
            has_stop
        }
        "image-set" => {
            args.iter().any(has_direct_top_level_var)
                && args.iter().all(|arg| {
                    if has_direct_top_level_var(arg) {
                        is_valid_var_image_set_option(arg)
                    } else {
                        is_valid_image_set_option(arg)
                    }
                })
        }
        "cross-fade" => args.iter().all(is_valid_cross_fade_arg),
        _ => false,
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
        SyntaxDataType::TransformFunction => is_transform_fn(v),
        SyntaxDataType::TransformList => match v {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => !items.is_empty() && items.iter().all(is_transform_fn),
            other => is_transform_fn(other),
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

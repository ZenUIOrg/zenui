//! `@media`、`@container`、`@supports` 与 `@starting-style` 条件求值。
//!
//! `@media` 与 `@container` 均严格采用 Kleene 三值逻辑（`True` / `False` / `Unknown`），
//! 使缺失查询容器或未知媒体特性在 `not (...)` 取反下保持 `Unknown` 并在顶层坍缩为 `false`；
//! `FULL_CASCADE @supports` 与预级联过滤共用 [`super::decl_validate::is_valid_full_cascade_decl`]。

use zenui_css::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, MediaCondition, MediaFeature, MediaQuery,
    MediaQueryList, MediaType, RangeOp, SupportsCondition,
};
use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::parser::{RuleCondition, parse_inline_style};
use zenui_css::value::{CssValue, Unit};

use super::capability::{CapabilityMatrix, CapabilityProfile};
use super::decl_validate::is_valid_full_cascade_decl;
use super::facts::{ContainerTypeFact, Environment, Facts, FactsInner, PseudoStateFlags};
use super::property::{PropertyId, StandardProperty};
use super::types::{
    CascadeMediaType, ColorSchemePref, ContrastPref, ForcedColorsPref, HoverPref, PointerPref,
    ReducedMotionPref,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TriBool {
    True,
    False,
    Unknown,
}

impl TriBool {
    const fn from_bool(b: bool) -> Self {
        if b { Self::True } else { Self::False }
    }

    const fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    const fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }

    const fn is_true(self) -> bool {
        matches!(self, Self::True)
    }
}

/// 判断规则的全部外层条件（`@media`、`@container`、`@supports`、`@starting-style`）是否同时成立。
pub(crate) fn conditions_active(
    conditions: &[RuleCondition],
    facts: &Facts,
    env: &Environment,
) -> bool {
    conditions.iter().all(|cond| match cond {
        RuleCondition::Media(list) => eval_media_query_list(list, env),
        RuleCondition::Container(query) => eval_container_query(query, facts, env),
        RuleCondition::Supports(sup) => eval_supports_condition(sup, env.capability),
        RuleCondition::StartingStyle => facts
            .subject()
            .is_some_and(|n| n.states.contains(PseudoStateFlags::STARTING_STYLE)),
    })
}

/// 在给定能力矩阵下求值 `@supports` 条件。
pub(crate) fn eval_supports_condition(cond: &SupportsCondition, matrix: CapabilityMatrix) -> bool {
    if matrix.profile() == CapabilityProfile::Current {
        return matrix.evaluate_supports(cond);
    }
    cond.evaluate(&full_cascade_supports_decl, &|sel| {
        zenui_css::selector::parse_selector_list(
            sel,
            zenui_css::selector::SelectorProfile::FullCascade,
        )
        .is_ok_and(|list| list.selectors.len() == 1)
    })
}

fn full_cascade_supports_decl(property: &str, value: &str) -> bool {
    let prop_trimmed = property.trim();
    if prop_trimmed.is_empty() {
        return false;
    }
    // CSS Custom Properties 1: 自定义属性允许空值（如 `@supports (--x: )` / `@supports (--x:)`），
    // 只需词法合法且分隔符配对平衡、无顶层分号。
    if PropertyId::is_valid_custom_name(prop_trimmed) {
        return is_balanced_custom_value(value);
    }
    let val_trimmed = value.trim();
    if val_trimmed.is_empty() {
        return false;
    }
    let decl_text = format!("{prop_trimmed}: {val_trimmed}");
    let Ok(parsed) = parse_inline_style(&decl_text) else {
        return false;
    };
    let [decl] = parsed.as_slice() else {
        return false;
    };
    let lower = decl.property.to_ascii_lowercase();
    let Some(std_prop) = StandardProperty::from_css_name(&lower) else {
        return false;
    };
    is_valid_full_cascade_decl(std_prop, &decl.value, Some(&decl.raw_value))
}

fn is_balanced_custom_value(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    let mut slice = tokens.as_slice();
    while matches!(slice.first().map(|t| &t.token), Some(CssToken::Whitespace)) {
        slice = &slice[1..];
    }
    while matches!(slice.last().map(|t| &t.token), Some(CssToken::Whitespace)) {
        slice = &slice[..slice.len() - 1];
    }
    // CSS Syntax 3：允许尾部 `!important`，但禁止其它顶层 `!` 或 `;`。
    if slice.len() >= 2
        && matches!(&slice[slice.len() - 1].token, CssToken::Ident(kw) if kw.eq_ignore_ascii_case("important"))
    {
        let mut bang_idx = slice.len() - 2;
        while bang_idx > 0 && matches!(slice[bang_idx].token, CssToken::Whitespace) {
            bang_idx -= 1;
        }
        if matches!(slice[bang_idx].token, CssToken::Delim('!')) {
            slice = &slice[..bang_idx];
        }
    }
    let mut stack: Vec<u8> = Vec::new();
    for tok in slice {
        match tok.token {
            CssToken::Semicolon | CssToken::Delim('!') if stack.is_empty() => return false,
            CssToken::Function(_) | CssToken::LeftParen => stack.push(b')'),
            CssToken::LeftBracket => stack.push(b']'),
            CssToken::LeftBrace => stack.push(b'}'),
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                let expected = match tok.token {
                    CssToken::RightParen => b')',
                    CssToken::RightBracket => b']',
                    _ => b'}',
                };
                if stack.pop() != Some(expected) {
                    return false;
                }
            }
            _ => {}
        }
    }
    stack.is_empty()
}

fn eval_media_query_list(list: &MediaQueryList, env: &Environment) -> bool {
    if list.queries.is_empty() {
        return true;
    }
    list.queries
        .iter()
        .any(|q| eval_media_query(q, env).is_true())
}

fn eval_media_query(query: &MediaQuery, env: &Environment) -> TriBool {
    let type_match = match query.media_type {
        None | Some(MediaType::All) => TriBool::True,
        Some(MediaType::Screen) => TriBool::from_bool(env.media_type == CascadeMediaType::Screen),
        Some(MediaType::Print) => TriBool::from_bool(env.media_type == CascadeMediaType::Print),
    };
    let cond_match = match &query.condition {
        Some(cond) => eval_media_condition(cond, env),
        None => TriBool::True,
    };
    let combined = type_match.and(cond_match);
    if query.negated {
        combined.not()
    } else {
        combined
    }
}

fn eval_media_condition(cond: &MediaCondition, env: &Environment) -> TriBool {
    match cond {
        MediaCondition::Feature(feat) => eval_media_feature(feat, env),
        MediaCondition::Not(inner) => eval_media_condition(inner, env).not(),
        MediaCondition::And(items) => {
            let mut acc = TriBool::True;
            for item in items {
                acc = acc.and(eval_media_condition(item, env));
            }
            acc
        }
        MediaCondition::Or(items) => {
            let mut acc = TriBool::False;
            for item in items {
                acc = acc.or(eval_media_condition(item, env));
            }
            acc
        }
    }
}

fn eval_media_feature(feat: &MediaFeature, env: &Environment) -> TriBool {
    match feat {
        MediaFeature::Width { op, value } => {
            let Some(rhs) = eval_query_length_px(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(env.viewport_width.to_f64_px(), *op, rhs))
        }
        MediaFeature::Height { op, value } => {
            let Some(rhs) = eval_query_length_px(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(env.viewport_height.to_f64_px(), *op, rhs))
        }
        MediaFeature::Orientation(val) => {
            let is_portrait = env.viewport_height >= env.viewport_width;
            match val.to_ascii_lowercase().as_str() {
                "portrait" => TriBool::from_bool(is_portrait),
                "landscape" => TriBool::from_bool(!is_portrait),
                _ => TriBool::Unknown,
            }
        }
        MediaFeature::PrefersColorScheme(val) => match val.to_ascii_lowercase().as_str() {
            "light" => TriBool::from_bool(env.color_scheme == ColorSchemePref::Light),
            "dark" => TriBool::from_bool(env.color_scheme == ColorSchemePref::Dark),
            _ => TriBool::Unknown,
        },
        MediaFeature::PrefersReducedMotion(val) => match val.to_ascii_lowercase().as_str() {
            "no-preference" => {
                TriBool::from_bool(env.reduced_motion == ReducedMotionPref::NoPreference)
            }
            "reduce" => TriBool::from_bool(env.reduced_motion == ReducedMotionPref::Reduce),
            _ => TriBool::Unknown,
        },
        MediaFeature::PrefersContrast(val) => match val.to_ascii_lowercase().as_str() {
            "no-preference" => TriBool::from_bool(env.contrast == ContrastPref::NoPreference),
            "more" => TriBool::from_bool(env.contrast == ContrastPref::More),
            "less" => TriBool::from_bool(env.contrast == ContrastPref::Less),
            "custom" => TriBool::from_bool(env.contrast == ContrastPref::Custom),
            _ => TriBool::Unknown,
        },
        MediaFeature::ForcedColors(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.forced_colors == ForcedColorsPref::None),
            "active" => TriBool::from_bool(env.forced_colors == ForcedColorsPref::Active),
            _ => TriBool::Unknown,
        },
        MediaFeature::Pointer(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.pointer == PointerPref::None),
            "coarse" => TriBool::from_bool(env.pointer == PointerPref::Coarse),
            "fine" => TriBool::from_bool(env.pointer == PointerPref::Fine),
            _ => TriBool::Unknown,
        },
        MediaFeature::AnyPointer(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.any_pointer == PointerPref::None),
            "coarse" => TriBool::from_bool(env.any_pointer == PointerPref::Coarse),
            "fine" => TriBool::from_bool(env.any_pointer == PointerPref::Fine),
            _ => TriBool::Unknown,
        },
        MediaFeature::Hover(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.hover == HoverPref::None),
            "hover" => TriBool::from_bool(env.hover == HoverPref::Hover),
            _ => TriBool::Unknown,
        },
        MediaFeature::AnyHover(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.any_hover == HoverPref::None),
            "hover" => TriBool::from_bool(env.any_hover == HoverPref::Hover),
            _ => TriBool::Unknown,
        },
        MediaFeature::Other { .. } => TriBool::Unknown,
    }
}

fn eval_container_query(query: &ContainerQuery, facts: &Facts, env: &Environment) -> bool {
    let needs_block = query
        .features
        .iter()
        .any(|f| matches!(f, ContainerFeature::BlockSize { .. }));
    let needs_inline = query
        .features
        .iter()
        .any(|f| matches!(f, ContainerFeature::InlineSize { .. }));
    let Some((width_px, height_px)) =
        find_nearest_container(facts, query.name.as_deref(), needs_inline, needs_block)
    else {
        return false;
    };
    let result = match &query.condition {
        Some(cond) => eval_container_condition(cond, width_px, height_px, env),
        None => TriBool::True,
    };
    let final_tri = if query.negated { result.not() } else { result };
    final_tri.is_true()
}

fn find_nearest_container(
    facts: &Facts,
    target_name: Option<&str>,
    needs_inline: bool,
    needs_block: bool,
) -> Option<(f64, f64)> {
    let FactsInner::InTree { tree, node } = &facts.inner else {
        return None;
    };
    let mut cursor = tree.parent(*node);
    while let Some(ancestor_id) = cursor {
        let ancestor = tree.tree_node(ancestor_id)?;
        let axis_ok = if needs_block {
            ancestor.facts.container_type == ContainerTypeFact::Size
        } else if needs_inline {
            matches!(
                ancestor.facts.container_type,
                ContainerTypeFact::InlineSize | ContainerTypeFact::Size
            )
        } else {
            ancestor.facts.container_type != ContainerTypeFact::Normal
        };
        let name_ok = match target_name {
            None => true,
            Some(name) => ancestor.facts.container_names.iter().any(|n| n == name),
        };
        if axis_ok && name_ok {
            return ancestor
                .facts
                .container_size
                .map(|(w, h)| (w.to_f64_px(), h.to_f64_px()));
        }
        cursor = ancestor.parent;
    }
    None
}

fn eval_container_condition(
    cond: &ContainerCondition,
    width_px: f64,
    height_px: f64,
    env: &Environment,
) -> TriBool {
    match cond {
        ContainerCondition::Feature(feat) => match feat {
            ContainerFeature::InlineSize { op, value } => {
                let Some(rhs) = eval_query_length_px(value, env) else {
                    return TriBool::Unknown;
                };
                TriBool::from_bool(compare_range(width_px, *op, rhs))
            }
            ContainerFeature::BlockSize { op, value } => {
                let Some(rhs) = eval_query_length_px(value, env) else {
                    return TriBool::Unknown;
                };
                TriBool::from_bool(compare_range(height_px, *op, rhs))
            }
            ContainerFeature::Other(_) => TriBool::Unknown,
        },
        ContainerCondition::Not(inner) => {
            eval_container_condition(inner, width_px, height_px, env).not()
        }
        ContainerCondition::And(items) => {
            let mut acc = TriBool::True;
            for item in items {
                acc = acc.and(eval_container_condition(item, width_px, height_px, env));
            }
            acc
        }
        ContainerCondition::Or(items) => {
            let mut acc = TriBool::False;
            for item in items {
                acc = acc.or(eval_container_condition(item, width_px, height_px, env));
            }
            acc
        }
    }
}

/// 媒体/容器查询中的长度换算：`rem`/`em` 始终按未乘 `text_scale` 的初始根字号计算（ADR-0075）。
fn eval_query_length_px(value: &CssValue, env: &Environment) -> Option<f64> {
    let base_rem = env.initial_root_font_size.to_f64_px();
    match value {
        CssValue::Number(v) if *v == 0.0 => Some(0.0),
        CssValue::Dimension { value: v, unit } => match unit {
            Unit::Px => Some(*v),
            Unit::Pt => Some(*v * (96.0 / 72.0)),
            Unit::Rem | Unit::Em => Some(*v * base_rem),
            Unit::Vw | Unit::Dvw | Unit::Svw | Unit::Lvw => {
                Some(*v * env.viewport_width.to_f64_px() / 100.0)
            }
            Unit::Vh | Unit::Dvh | Unit::Svh | Unit::Lvh => {
                Some(*v * env.viewport_height.to_f64_px() / 100.0)
            }
            Unit::Other(u) => match u.to_ascii_lowercase().as_str() {
                "in" => Some(*v * 96.0),
                "cm" => Some(*v * (96.0 / 2.54)),
                "mm" => Some(*v * (96.0 / 25.4)),
                "pc" => Some(*v * 16.0),
                "q" => Some(*v * (96.0 / 101.6)),
                "vmin" | "svmin" | "lvmin" | "dvmin" => Some(
                    *v * env
                        .viewport_width
                        .to_f64_px()
                        .min(env.viewport_height.to_f64_px())
                        / 100.0,
                ),
                "vmax" | "svmax" | "lvmax" | "dvmax" => Some(
                    *v * env
                        .viewport_width
                        .to_f64_px()
                        .max(env.viewport_height.to_f64_px())
                        / 100.0,
                ),
                "vi" | "svi" | "lvi" | "dvi" => Some(*v * env.viewport_width.to_f64_px() / 100.0),
                "vb" | "svb" | "lvb" | "dvb" => Some(*v * env.viewport_height.to_f64_px() / 100.0),
                _ => None,
            },
            _ => None,
        },
        CssValue::Calc(expr) => {
            let ctx = super::calc_eval::CalcContext {
                root_font_size_px: base_rem,
                elem_font_size_px: base_rem,
                viewport_width_px: env.viewport_width.to_f64_px(),
                viewport_height_px: env.viewport_height.to_f64_px(),
                text_scale: 1.0,
                scale_absolute_lengths: false,
                percent_basis_px: None,
            };
            super::calc_eval::eval_calc_to_px(expr, &ctx)
        }
        _ => None,
    }
}

fn compare_range(lhs: f64, op: RangeOp, rhs: f64) -> bool {
    const EPS: f64 = 1e-6;
    match op {
        RangeOp::Lt => lhs < rhs - EPS,
        RangeOp::Le => lhs <= rhs + EPS,
        RangeOp::Gt => lhs > rhs + EPS,
        RangeOp::Ge => lhs >= rhs - EPS,
        RangeOp::Eq => (lhs - rhs).abs() <= EPS,
    }
}

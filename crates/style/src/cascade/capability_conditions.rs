//! S01 能力矩阵的 `@media`、`@container`、`@starting-style` 规则条件校验。
//!
//! `@property` 语法解析与注册校验已统一沉入 [`super::property_syntax`]。

use zenui_css_value_parse::at_rule::{
    ContainerFeature, MediaCondition, MediaFeature, MediaType, SupportsCondition,
};
use zenui_css_value_parse::parser::RuleCondition;

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::is_static_length_value;
#[cfg(feature = "runtime-css")]
pub(super) use super::property_syntax::check_property_rule;
use super::property_syntax::truncate_diag_text;

pub(super) fn check_rule_condition(cond: &RuleCondition) -> Result<(), CapabilityError> {
    match cond {
        RuleCondition::StartingStyle => Ok(()),
        RuleCondition::Media(list) => {
            if list.queries.is_empty() {
                return Err(CapabilityError::new(
                    "@media",
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "empty `@media` query lists are outside ZenUI's S01 CURRENT profile"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "provide at least one supported media type or viewport/preference condition"
                        ),
                    },
                ));
            }
            for query in &list.queries {
                if matches!(query.media_type, Some(MediaType::Print | MediaType::Other)) {
                    return Err(CapabilityError::new(
                        "@media",
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "print and non-desktop `@media` types are outside ZenUI's desktop model"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use `screen`, `all`, or supported viewport/preference feature queries"
                            ),
                        },
                    ));
                }
                if query
                    .condition
                    .as_ref()
                    .is_some_and(media_condition_has_general_enclosed)
                {
                    return Err(CapabilityError::new(
                        "@media",
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "`@media` `<general-enclosed>` expressions are not enabled in S01 CURRENT profile"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use supported width/height, orientation, color-scheme, or pointer queries"
                            ),
                        },
                    ));
                }
                for feat in &query.features {
                    match feat {
                        MediaFeature::Width { value, .. } | MediaFeature::Height { value, .. } => {
                            if !is_static_length_value(value) {
                                return Err(CapabilityError::new(
                                    "@media",
                                    CapabilityStatus::Unsupported {
                                        reason: crate::cascade::capability::cap_reason!(
                                            "`@media` width/height conditions require a static CSS length (no `var()`)"
                                        ),
                                        suggestion: crate::cascade::capability::cap_hint!(
                                            "use a static length such as `48rem`, `640px`, or `calc(...)`"
                                        ),
                                    },
                                ));
                            }
                        }
                        MediaFeature::Orientation(v)
                            if !v.eq_ignore_ascii_case("portrait")
                                && !v.eq_ignore_ascii_case("landscape") =>
                        {
                            let v_diag = truncate_diag_text(v, 128);
                            return Err(CapabilityError::new(
                                format!("@media (orientation: {v_diag})"),
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`orientation` only accepts `portrait` or `landscape`"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use `(orientation: portrait)` or `(orientation: landscape)`"
                                    ),
                                },
                            ));
                        }
                        MediaFeature::PrefersColorScheme(v)
                            if !v.eq_ignore_ascii_case("light")
                                && !v.eq_ignore_ascii_case("dark") =>
                        {
                            let v_diag = truncate_diag_text(v, 128);
                            return Err(CapabilityError::new(
                                format!("@media (prefers-color-scheme: {v_diag})"),
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`prefers-color-scheme` only accepts `light` or `dark`"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use `(prefers-color-scheme: light)` or `(prefers-color-scheme: dark)`"
                                    ),
                                },
                            ));
                        }
                        MediaFeature::PrefersReducedMotion(v)
                            if !v.eq_ignore_ascii_case("no-preference")
                                && !v.eq_ignore_ascii_case("reduce") =>
                        {
                            let v_diag = truncate_diag_text(v, 128);
                            return Err(CapabilityError::new(
                                format!("@media (prefers-reduced-motion: {v_diag})"),
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`prefers-reduced-motion` only accepts `no-preference` or `reduce`"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use `(prefers-reduced-motion: reduce)` or `(prefers-reduced-motion: no-preference)`"
                                    ),
                                },
                            ));
                        }
                        MediaFeature::PrefersContrast(v)
                            if !["no-preference", "more", "less", "custom"]
                                .iter()
                                .any(|k| v.eq_ignore_ascii_case(k)) =>
                        {
                            let v_diag = truncate_diag_text(v, 128);
                            return Err(CapabilityError::new(
                                format!("@media (prefers-contrast: {v_diag})"),
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`prefers-contrast` only accepts `no-preference`, `more`, `less`, or `custom`"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use `(prefers-contrast: more)` or `(prefers-contrast: less)`"
                                    ),
                                },
                            ));
                        }
                        MediaFeature::ForcedColors(v)
                            if !v.eq_ignore_ascii_case("none")
                                && !v.eq_ignore_ascii_case("active") =>
                        {
                            let v_diag = truncate_diag_text(v, 128);
                            return Err(CapabilityError::new(
                                format!("@media (forced-colors: {v_diag})"),
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`forced-colors` only accepts `none` or `active`"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use `(forced-colors: active)` or `(forced-colors: none)`"
                                    ),
                                },
                            ));
                        }
                        MediaFeature::Pointer(v) | MediaFeature::AnyPointer(v)
                            if !["none", "coarse", "fine"]
                                .iter()
                                .any(|k| v.eq_ignore_ascii_case(k)) =>
                        {
                            let v_diag = truncate_diag_text(v, 128);
                            return Err(CapabilityError::new(
                                format!("@media (pointer: {v_diag})"),
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`pointer`/`any-pointer` only accept `none`, `coarse`, or `fine`"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use `none`, `coarse`, or `fine`"
                                    ),
                                },
                            ));
                        }
                        MediaFeature::Hover(v) | MediaFeature::AnyHover(v)
                            if !v.eq_ignore_ascii_case("none")
                                && !v.eq_ignore_ascii_case("hover") =>
                        {
                            let v_diag = truncate_diag_text(v, 128);
                            return Err(CapabilityError::new(
                                format!("@media (hover: {v_diag})"),
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`hover`/`any-hover` only accept `none` or `hover`"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use `(hover: hover)` or `(hover: none)`"
                                    ),
                                },
                            ));
                        }
                        MediaFeature::AspectRatio { .. }
                        | MediaFeature::Resolution { .. }
                        | MediaFeature::Color { .. }
                        | MediaFeature::Monochrome { .. }
                        | MediaFeature::ColorIndex { .. }
                        | MediaFeature::DevicePixelRatio { .. } => {
                            return Err(CapabilityError::new(
                                "@media",
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "extended `@media` numeric/ratio/resolution features are not enabled in S01 CURRENT profile"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use supported width/height, orientation, color-scheme, or pointer queries"
                                    ),
                                },
                            ));
                        }
                        MediaFeature::Other { name, .. } => {
                            let name_diag = truncate_diag_text(name, 128);
                            return Err(CapabilityError::new(
                                format!("@media ({name_diag})"),
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "unsupported `@media` feature in ZenUI"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use supported width/height, color-scheme, reduced-motion, contrast, forced-colors, orientation, or pointer queries"
                                    ),
                                },
                            ));
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        }
        RuleCondition::Container(list) => {
            if list.queries.len() != 1 {
                return Err(CapabilityError::new(
                    "@container",
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "comma-separated `@container` query lists are not enabled in S01 CURRENT profile"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "use a single `@container` query or switch to `CapabilityMatrix::FULL_CASCADE`"
                        ),
                    },
                ));
            }
            let cq = &list.queries[0];
            if let Some(name) = &cq.name
                && [
                    "none",
                    "and",
                    "or",
                    "not",
                    "default",
                    "initial",
                    "inherit",
                    "unset",
                    "revert",
                    "revert-layer",
                ]
                .iter()
                .any(|k| name.eq_ignore_ascii_case(k))
            {
                let name_diag = truncate_diag_text(name, 128);
                return Err(CapabilityError::new(
                    format!("@container {name_diag}"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "reserved keyword cannot be used as an `@container` query name"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "choose a valid container identifier such as `card` or `sidebar`"
                        ),
                    },
                ));
            }
            if cq.condition.is_none() {
                return Err(CapabilityError::new(
                    "@container",
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "name-only `@container` queries require a size condition in S01"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "add a size condition such as `@container sidebar (width >= 30rem)`"
                        ),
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
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`@container` size conditions require a static CSS length (no `var()`)"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use a static length such as `30rem`, `480px`, or `calc(...)`"
                                    ),
                                },
                            ));
                        }
                    }
                    ContainerFeature::Orientation(val) => {
                        let val_diag = truncate_diag_text(val, 128);
                        return Err(CapabilityError::new(
                            format!("@container (orientation: {val_diag})"),
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "`@container (orientation: ...)` is not enabled in S01 CURRENT profile"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "use inline-size or block-size range conditions"
                                ),
                            },
                        ));
                    }
                    ContainerFeature::AspectRatio { .. } => {
                        return Err(CapabilityError::new(
                            "@container (aspect-ratio)",
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "`@container (aspect-ratio ...)` is not enabled in S01 CURRENT profile"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "use inline-size or block-size range conditions"
                                ),
                            },
                        ));
                    }
                    ContainerFeature::Boolean(name) => {
                        let name_diag = truncate_diag_text(name, 128);
                        return Err(CapabilityError::new(
                            format!("@container ({name_diag})"),
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "boolean `@container` size features require explicit range comparisons in ZenUI"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "use an explicit range such as `@container (width > 0px)` or `@container (min-width: 30rem)`"
                                ),
                            },
                        ));
                    }
                    ContainerFeature::Style(_) => {
                        return Err(CapabilityError::new(
                            "@container style(…)",
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "`@container style(...)` style queries are not enabled in S01 CURRENT profile"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "use inline-size or block-size range conditions"
                                ),
                            },
                        ));
                    }
                    ContainerFeature::Other(name) => {
                        let name_diag = truncate_diag_text(name, 128);
                        return Err(CapabilityError::new(
                            format!("@container {name_diag}(…)"),
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "unsupported `@container` query function in ZenUI"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "use inline-size or block-size range conditions"
                                ),
                            },
                        ));
                    }
                }
            }
            Ok(())
        }
        RuleCondition::Supports(cond) => {
            if supports_condition_has_full_cascade_only(cond) {
                return Err(CapabilityError::new(
                    "@supports",
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "`@supports` `font-tech()`, `font-format()`, and `<general-enclosed>` are not enabled in S01 CURRENT profile"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "use supported `(property: value)` or `selector(...)` conditions"
                        ),
                    },
                ));
            }
            Ok(())
        }
    }
}

fn supports_condition_has_full_cascade_only(cond: &SupportsCondition) -> bool {
    let mut stack = vec![cond];
    while let Some(node) = stack.pop() {
        match node {
            SupportsCondition::FontTech(_)
            | SupportsCondition::FontFormat(_)
            | SupportsCondition::GeneralEnclosed => return true,
            SupportsCondition::Declaration { .. } | SupportsCondition::Selector(_) => {}
            SupportsCondition::Not(inner) => stack.push(inner),
            SupportsCondition::And(lhs, rhs) | SupportsCondition::Or(lhs, rhs) => {
                stack.push(lhs);
                stack.push(rhs);
            }
        }
    }
    false
}

fn media_condition_has_general_enclosed(cond: &MediaCondition) -> bool {
    let mut stack = vec![cond];
    while let Some(node) = stack.pop() {
        match node {
            MediaCondition::GeneralEnclosed => return true,
            MediaCondition::Feature(_) => {}
            MediaCondition::Not(inner) => stack.push(inner),
            MediaCondition::And(items) | MediaCondition::Or(items) => stack.extend(items.iter()),
        }
    }
    false
}

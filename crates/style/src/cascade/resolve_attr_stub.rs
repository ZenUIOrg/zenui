//! `css-attr` 未编入且未开启 `runtime-css` 时的精简 `attr()` 闭默认桩模块。
//!
//! 保留 `contains_attr_call_ascii` 与公共共享代换预算函数供 `caps.rs` / `resolve_var.rs`
//! 精准检测并拦截 `attr(...)`，而将全部 `attr()` 求值器裁出最小构建二进制。

use std::collections::HashSet;

use zenui_css_value_parse::lexer::{CssToken, SpannedToken, tokenize};

use super::facts::{Facts, ResolveError, StrictMissing};
use super::property::CustomPropId;
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_DEPTH};
use super::resolve_custom::{CustomLookup, CustomResolver};
use super::resolve_var::{
    SubstitutedText, find_matching_paren, has_real_var_or_attr_token, split_var_args,
};
use super::sheet::PropertySyntax;

/// 快速检测原始文本是否包含 ASCII 大小写无关的 `attr(`（零堆分配）。
pub(crate) fn contains_attr_call_ascii(s: &str) -> bool {
    s.as_bytes()
        .windows(5)
        .any(|w| w.eq_ignore_ascii_case(b"attr("))
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum AttrKind<'a> {
    Legacy,
    RawString,
    Number,
    Unit(&'a str),
    TypeSyntax(&'a [SpannedToken]),
    UnknownUnit,
}

#[allow(dead_code)]
pub(crate) enum StandardAttrOutcome<'a> {
    Present(String),
    EmptyString,
    EmptyFallback,
    Fallback {
        attr_name: &'a str,
        fallback: &'a str,
    },
    Invalid,
    Cycle(String),
}

#[allow(dead_code)]
pub(crate) enum CustomAttrOutcome {
    Pending(Vec<CustomPropId>),
    Resolved { value: String, attr_tainted: bool },
    MissingTheme(String),
    Invalid,
}

#[allow(dead_code)]
pub(crate) enum AttrActiveProbe {
    Succeeded,
    Fallback,
    BubbleCycle,
}

/// 消耗 1 步共享代换预算；归零时返回 [`ResolveError::EvalDepthExceeded`]。
pub(crate) fn consume_subst_step(
    remaining_steps: &mut usize,
    property: &str,
) -> Result<(), ResolveError> {
    if *remaining_steps == 0 {
        return Err(ResolveError::EvalDepthExceeded {
            property: property.chars().take(64).collect(),
        });
    }
    *remaining_steps -= 1;
    Ok(())
}

#[allow(dead_code)]
pub(crate) struct AttrFallback<'a> {
    pub(crate) text: &'a str,
    pub(crate) has_trailing_ws_after_token: bool,
}

pub(crate) fn trim_end_css_ws(s: &str) -> &str {
    zenui_css_value_parse::lexer::trim_end_css_ascii_ws(s)
}

pub(crate) fn parse_attr_header<'a>(
    _src: &'a str,
    _inner: &'a [SpannedToken],
) -> Option<(&'a str, AttrKind<'a>, Option<AttrFallback<'a>>)> {
    None
}

pub(crate) fn eval_attr_number_value(_attr_val: &str) -> Option<String> {
    None
}

pub(crate) fn eval_attr_unit_value(_attr_val: &str, _unit: &str) -> Option<String> {
    None
}

#[allow(dead_code)]
pub(crate) enum AttrPrepareOutcome {
    Valid(String),
    Invalid,
    BudgetExceeded,
}

pub(crate) fn prepare_attr_type_syntax_input(_attr_val: &str) -> AttrPrepareOutcome {
    AttrPrepareOutcome::Invalid
}

pub(crate) fn parse_allowed_attr_syntax(
    _syntax_tokens: &[SpannedToken],
) -> Option<Option<PropertySyntax>> {
    None
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_attr_in_standard_prop<'a>(
    _src: &'a str,
    _inner: &'a [SpannedToken],
    _custom: &CustomResolver<'_>,
    _facts: &Facts,
    _strict_missing: StrictMissing<'_>,
    _for_font_size: bool,
    _active_attrs: &mut Vec<String>,
    _depth: usize,
    remaining_steps: &mut usize,
) -> Result<StandardAttrOutcome<'a>, ResolveError> {
    consume_subst_step(remaining_steps, "attr()")?;
    Err(ResolveError::UnsupportedRenderCapability {
        capability: "CSS Values 5 attr()",
        feature: "css-attr",
    })
}

#[allow(dead_code)]
pub(crate) enum StandardSubOutcome {
    Value(SubstitutedText),
    Invalid,
    Cycle(String),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_attr_in_custom_step(
    _src: &str,
    _inner: &[SpannedToken],
    _facts: &Facts,
    _lookup_var: &dyn Fn(&str) -> CustomLookup,
    _strict_missing: StrictMissing<'_>,
    _from_theme: bool,
    _full_cascade: bool,
    _steps: usize,
    remaining_steps: &mut usize,
) -> Result<CustomAttrOutcome, ResolveError> {
    consume_subst_step(remaining_steps, "attr()")?;
    Err(ResolveError::UnsupportedRenderCapability {
        capability: "CSS Values 5 attr()",
        feature: "css-attr",
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn probe_attr_type_syntax_active(
    _attr_name: &str,
    _trimmed: &str,
    _parsed_syntax: Option<&PropertySyntax>,
    _facts: &Facts,
    _lookup_var: &dyn Fn(&str) -> CustomLookup,
    _full_cascade: bool,
    _active_attrs: &mut Vec<String>,
    _depth: usize,
    _remaining_steps: &mut usize,
) -> AttrActiveProbe {
    AttrActiveProbe::Fallback
}

/// 提取 `raw` 中当前处于活跃求值路径的 `Pending` 自定义属性目标（仅穿透 `var()` 及其回退），
/// 保证关闭 `css-attr` 时纯 `var(--*)` 成环拆分与非环依赖回退与完整求值器保持完全一致；
/// 命中任意活跃 `attr(` 时立即短路返回，防止内嵌或后续 `var()` 伪造依赖环吞掉闭默认错误。
pub(crate) fn extract_active_pending_targets(
    raw: &str,
    _facts: &Facts,
    lookup_var: &dyn Fn(&str) -> CustomLookup,
    _full_cascade: bool,
) -> Vec<CustomPropId> {
    let mut out = Vec::new();
    let mut seen: HashSet<CustomPropId> = HashSet::new();
    let mut remaining_steps = MAX_SUBST_STEPS;
    let _ = collect_pending_var_targets(
        raw,
        lookup_var,
        &mut out,
        &mut seen,
        0,
        &mut remaining_steps,
    );
    out
}

fn collect_pending_var_targets(
    raw: &str,
    lookup_var: &dyn Fn(&str) -> CustomLookup,
    out: &mut Vec<CustomPropId>,
    seen: &mut HashSet<CustomPropId>,
    depth: usize,
    remaining_steps: &mut usize,
) -> bool {
    if depth > MAX_VAR_DEPTH || *remaining_steps == 0 || !has_real_var_or_attr_token(raw) {
        return false;
    }
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    let mut i = 0;
    while i < tokens.len() && *remaining_steps > 0 {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("attr")
        {
            // 桩模式下进入任意真实 `attr(` 均会在流式求值处立即短路（完整 `attr(...)` 返回
            // `UnsupportedRenderCapability`，未闭合 `attr(` 返回 `Invalid`），绝不求值其参数或后续记号。
            return true;
        }
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            *remaining_steps = remaining_steps.saturating_sub(1);
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, fb)) = split_var_args(raw, inner) {
                match lookup_var(&var_name) {
                    CustomLookup::Pending => {
                        if let Some(cid) = CustomPropId::lookup_existing(&var_name)
                            && seen.insert(cid)
                        {
                            out.push(cid);
                        }
                    }
                    CustomLookup::Valid { .. } => {}
                    CustomLookup::GuaranteedInvalid | CustomLookup::Missing(_) => {
                        if let Some(fb_raw) = fb
                            && collect_pending_var_targets(
                                fb_raw,
                                lookup_var,
                                out,
                                seen,
                                depth + 1,
                                remaining_steps,
                            )
                        {
                            return true;
                        }
                    }
                }
            }
            i = close_idx + 1;
            continue;
        }
        i += 1;
    }
    false
}

pub(crate) fn has_attr_tainted_url(_text: &str, tainted_spans: &[(usize, usize)]) -> bool {
    !tainted_spans.is_empty()
}

pub(crate) type FontDeferSpanList = Vec<(CustomPropId, usize, usize)>;

type FontDeferExpandFn<'a> = dyn FnMut(&str, &mut Vec<String>, &mut usize, &mut FontDeferSpanList) -> FontDeferSubOutcome
    + 'a;

#[allow(dead_code)]
pub(crate) enum FontDeferSubOutcome {
    Value { text: String, hit_deferred: bool },
    Invalid,
    Cycle(String),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn expand_non_deferred_attr_for_font(
    _raw: &str,
    _inner: &[SpannedToken],
    _facts: &Facts,
    _depth: usize,
    _from_theme: bool,
    _full_cascade: bool,
    _lookup_var: &dyn Fn(&str) -> CustomLookup,
    _active_attrs: &mut Vec<String>,
    remaining_steps: &mut usize,
    _spans: &mut FontDeferSpanList,
    _expand_sub: &mut FontDeferExpandFn<'_>,
) -> FontDeferSubOutcome {
    if *remaining_steps == 0 {
        return FontDeferSubOutcome::Invalid;
    }
    *remaining_steps -= 1;
    FontDeferSubOutcome::Invalid
}

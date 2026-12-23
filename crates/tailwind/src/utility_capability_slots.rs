//! Tailwind 内部 `--tw-*` 组合槽与任意值显式数据类型提示的能力校验。

use zenui_css::lexer::{
    CssToken, SpannedToken, has_top_level_semicolon, render_tokens_raw, tokenize, trim_ws_tokens,
};
use zenui_css::value::parse_value;
use zenui_style::cascade::{CapabilityError, CapabilityMatrix, CapabilityStatus};

use crate::candidate::split_top_level;
use crate::compile_util::{ThemeLookup, expand_theme_functions_in_at_rule};
use crate::ecma::trim_js;
use crate::order::{Variant, VariantValue, VariantValueKind};
use crate::utility_capability::VariantThresholdLookup;
use crate::value_ast::{FlatValueAst, FlatValueNode, UnmatchedCloseParen};

/// 检测任意声明值在顶层（非括号/方括号/大括号内部）是否携带非法 `;`，
/// 防止尾部 `;` 在 `parse_inline_style` 拆分空切片时被静默吸收。
pub(crate) fn value_has_top_level_semicolon(val: &str) -> bool {
    has_top_level_semicolon(val)
}

/// 校验全部 Tailwind 内部 `--tw-*` 组合槽（穷举覆盖 `TW_PROPERTIES` 全部 127 项），
/// 防止非法任意轴值或延后/不支持特性借自定义属性绕过 S01 门禁。
pub(crate) fn check_tailwind_internal_prop(
    property: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<bool, CapabilityError> {
    match property {
        "--tw-translate-x"
        | "--tw-translate-y"
        | "--tw-enter-translate-x"
        | "--tw-enter-translate-y"
        | "--tw-exit-translate-x"
        | "--tw-exit-translate-y" => {
            check_single_axis_tw_value(property, "translate", val, matrix)?;
            Ok(true)
        }
        // Tailwind 4 数值 `scale-*`（如 `scale-50`）在发出 2D `scale: var(--tw-scale-x) var(--tw-scale-y)` 时
        // 会伴随写入惰性槽位 `--tw-scale-z`，因此此处与 x/y 同步按单轴 `scale` 值校验，拒绝非法任意值同时放行 `scale-*`。
        "--tw-scale-x" | "--tw-scale-y" | "--tw-scale-z" | "--tw-enter-scale"
        | "--tw-exit-scale" => {
            check_single_axis_tw_value(property, "scale", val, matrix)?;
            Ok(true)
        }
        "--tw-enter-opacity" | "--tw-exit-opacity" => {
            check_tw_slot_as_property(property, "opacity", val, matrix)?;
            Ok(true)
        }
        "--tw-enter-rotate" | "--tw-exit-rotate" => {
            check_tw_slot_as_property(property, "rotate", val, matrix)?;
            Ok(true)
        }
        "--tw-animation-duration" => {
            check_tw_slot_as_property(property, "animation-duration", val, matrix)?;
            Ok(true)
        }
        "--tw-animation-delay" => {
            check_tw_slot_as_property(property, "animation-delay", val, matrix)?;
            Ok(true)
        }
        "--tw-animation-direction" => {
            check_tw_slot_as_property(property, "animation-direction", val, matrix)?;
            Ok(true)
        }
        "--tw-animation-fill-mode" => {
            check_tw_slot_as_property(property, "animation-fill-mode", val, matrix)?;
            Ok(true)
        }
        "--tw-animation-iteration-count" => {
            check_tw_slot_as_property(property, "animation-iteration-count", val, matrix)?;
            Ok(true)
        }
        "--tw-border-style" | "--tw-outline-style" | "--tw-ease" | "--tw-duration"
        | "--tw-font-weight" | "--tw-leading" | "--tw-tracking" => {
            let target = tw_slot_target_property(property).expect("known --tw-* slot");
            check_tw_slot_as_property(property, target, val, matrix)?;
            Ok(true)
        }
        "--tw-space-x-reverse"
        | "--tw-space-y-reverse"
        | "--tw-divide-x-reverse"
        | "--tw-divide-y-reverse" => {
            check_tw_slot_as_property(property, "flex-grow", val, matrix)?;
            Ok(true)
        }
        "--tw-skew-x" | "--tw-skew-y" => {
            check_tw_slot_as_property(property, "transform", val, matrix)?;
            Ok(true)
        }
        "--tw-gradient-from"
        | "--tw-gradient-via"
        | "--tw-gradient-to"
        | "--tw-shadow-color"
        | "--tw-inset-shadow-color"
        | "--tw-text-shadow-color"
        | "--tw-ring-color"
        | "--tw-inset-ring-color"
        | "--tw-ring-offset-color" => {
            check_tw_slot_as_property(property, "color", val, matrix)?;
            Ok(true)
        }
        "--tw-scrollbar-thumb" | "--tw-scrollbar-track" => {
            check_tw_strict_color_slot(property, val, matrix)?;
            Ok(true)
        }
        "--tw-gradient-from-position"
        | "--tw-gradient-via-position"
        | "--tw-gradient-to-position" => {
            check_single_axis_tw_value(property, "translate", val, matrix)?;
            Ok(true)
        }
        "--tw-gradient-position" => {
            check_tw_gradient_slot(property, val, true, matrix)?;
            Ok(true)
        }
        "--tw-gradient-stops" | "--tw-gradient-via-stops" => {
            check_tw_gradient_slot(property, val, false, matrix)?;
            Ok(true)
        }
        "--tw-shadow"
        | "--tw-inset-shadow"
        | "--tw-ring-shadow"
        | "--tw-inset-ring-shadow"
        | "--tw-ring-offset-shadow" => {
            check_tw_slot_as_property(property, "box-shadow", val, matrix)?;
            check_tw_shadow_color_fallbacks(property, val, matrix)?;
            Ok(true)
        }
        "--tw-shadow-alpha" | "--tw-inset-shadow-alpha" | "--tw-text-shadow-alpha" => {
            check_tw_slot_as_property(property, "opacity", val, matrix)?;
            Ok(true)
        }
        "--tw-ring-offset-width" => {
            check_tw_slot_as_property(property, "border-top-width", val, matrix)?;
            Ok(true)
        }
        "--tw-ring-inset" => {
            check_tw_keyword_slot(property, val, &["inset"], "use `ring-inset`")?;
            Ok(true)
        }
        "--tw-content" => {
            check_tw_slot_as_property(property, "content", val, matrix)?;
            Ok(true)
        }
        "--tw-ordinal"
        | "--tw-slashed-zero"
        | "--tw-numeric-figure"
        | "--tw-numeric-spacing"
        | "--tw-numeric-fraction" => {
            check_tw_slot_as_property(property, "font-variant-numeric", val, matrix)?;
            Ok(true)
        }
        "--tw-blur"
        | "--tw-brightness"
        | "--tw-contrast"
        | "--tw-grayscale"
        | "--tw-hue-rotate"
        | "--tw-invert"
        | "--tw-opacity"
        | "--tw-saturate"
        | "--tw-sepia"
        | "--tw-drop-shadow"
        | "--tw-drop-shadow-size" => {
            check_tw_filter_slot(property, "filter", val, matrix)?;
            Ok(true)
        }
        "--tw-drop-shadow-color" => {
            check_tw_slot_as_property(property, "color", val, matrix)?;
            Ok(true)
        }
        "--tw-drop-shadow-alpha" => {
            check_tw_slot_as_property(property, "opacity", val, matrix)?;
            Ok(true)
        }
        "--tw-backdrop-blur"
        | "--tw-backdrop-brightness"
        | "--tw-backdrop-contrast"
        | "--tw-backdrop-grayscale"
        | "--tw-backdrop-hue-rotate"
        | "--tw-backdrop-invert"
        | "--tw-backdrop-opacity"
        | "--tw-backdrop-saturate"
        | "--tw-backdrop-sepia" => {
            check_tw_filter_slot(property, "backdrop-filter", val, matrix)?;
            Ok(true)
        }
        "--tw-scroll-snap-strictness" => {
            check_tw_keyword_slot(
                property,
                val,
                &["proximity", "mandatory"],
                "use `snap-proximity` or `snap-mandatory`",
            )?;
            Ok(true)
        }
        "--tw-contain-size"
        | "--tw-contain-layout"
        | "--tw-contain-paint"
        | "--tw-contain-style" => {
            let (allowed, hint): (&[&str], &'static str) = match property {
                "--tw-contain-size" => (
                    &["size", "inline-size"],
                    "use `contain-size` or `contain-inline-size`",
                ),
                "--tw-contain-layout" => (&["layout"], "use `contain-layout`"),
                "--tw-contain-paint" => (&["paint"], "use `contain-paint`"),
                _ => (&["style"], "use `contain-style`"),
            };
            check_tw_keyword_slot(property, val, allowed, hint)?;
            Ok(true)
        }
        "--tw-border-spacing-x" | "--tw-border-spacing-y" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Unsupported {
                reason: "table `border-spacing` is outside ZenUI's Flex/Grid layout model",
                suggestion: "use `gap` in Flex or Grid containers",
            },
        )),
        "--tw-translate-z" | "--tw-rotate-x" | "--tw-rotate-y" | "--tw-rotate-z" => {
            Err(CapabilityError::new(
                property.to_owned(),
                CapabilityStatus::Unsupported {
                    reason: "3D transform composition slots are outside ZenUI's 2D paint transform model",
                    suggestion: "use 2D `translate-x-*`/`translate-y-*`, `scale-*`, or `rotate-*` in S01",
                },
            ))
        }
        "--tw-pan-x" | "--tw-pan-y" | "--tw-pinch-zoom" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Unsupported {
                reason: "browser `touch-action` gesture slots are not supported in ZenUI",
                suggestion: "handle pointer and scroll gestures explicitly in ZenUI",
            },
        )),
        _ => crate::utility_capability_s09::check_tw_mask_slot(property, val, matrix),
    }
}

pub(crate) fn tw_slot_target_property(property: &str) -> Option<&'static str> {
    match property {
        "--tw-translate-x" | "--tw-translate-y" => Some("translate"),
        "--tw-scale-x" | "--tw-scale-y" | "--tw-scale-z" => Some("scale"),
        "--tw-skew-x" | "--tw-skew-y" => Some("rotate"),
        "--tw-border-style" => Some("border-style"),
        "--tw-outline-style" => Some("outline-style"),
        "--tw-ease" => Some("transition-timing-function"),
        "--tw-duration" => Some("transition-duration"),
        "--tw-font-weight" => Some("font-weight"),
        "--tw-leading" => Some("line-height"),
        "--tw-tracking" => Some("letter-spacing"),
        "--tw-gradient-from"
        | "--tw-gradient-via"
        | "--tw-gradient-to"
        | "--tw-shadow-color"
        | "--tw-inset-shadow-color"
        | "--tw-text-shadow-color"
        | "--tw-drop-shadow-color"
        | "--tw-ring-color"
        | "--tw-inset-ring-color"
        | "--tw-ring-offset-color"
        | "--tw-scrollbar-thumb"
        | "--tw-scrollbar-track" => Some("color"),
        "--tw-gradient-from-position"
        | "--tw-gradient-via-position"
        | "--tw-gradient-to-position" => Some("translate"),
        "--tw-shadow"
        | "--tw-inset-shadow"
        | "--tw-ring-shadow"
        | "--tw-inset-ring-shadow"
        | "--tw-ring-offset-shadow" => Some("box-shadow"),
        "--tw-blur" | "--tw-backdrop-blur" => Some("filter-blur"),
        "--tw-brightness"
        | "--tw-contrast"
        | "--tw-grayscale"
        | "--tw-invert"
        | "--tw-opacity"
        | "--tw-saturate"
        | "--tw-sepia"
        | "--tw-backdrop-brightness"
        | "--tw-backdrop-contrast"
        | "--tw-backdrop-grayscale"
        | "--tw-backdrop-invert"
        | "--tw-backdrop-opacity"
        | "--tw-backdrop-saturate"
        | "--tw-backdrop-sepia" => Some("opacity"),
        "--tw-hue-rotate"
        | "--tw-backdrop-hue-rotate"
        | "--tw-mask-linear-position"
        | "--tw-mask-conic-position" => Some("rotate"),
        "--tw-mask-radial-position" => Some("mask-position"),
        "--tw-mask-radial-size" => Some("mask-size"),
        "--tw-mask-conic-from-position" | "--tw-mask-conic-to-position" => Some("mask-conic-stop"),
        "--tw-mask-linear-from-color"
        | "--tw-mask-linear-to-color"
        | "--tw-mask-radial-from-color"
        | "--tw-mask-radial-to-color"
        | "--tw-mask-conic-from-color"
        | "--tw-mask-conic-to-color"
        | "--tw-mask-top-from-color"
        | "--tw-mask-top-to-color"
        | "--tw-mask-right-from-color"
        | "--tw-mask-right-to-color"
        | "--tw-mask-bottom-from-color"
        | "--tw-mask-bottom-to-color"
        | "--tw-mask-left-from-color"
        | "--tw-mask-left-to-color" => Some("color"),
        "--tw-mask-linear-from-position"
        | "--tw-mask-linear-to-position"
        | "--tw-mask-radial-from-position"
        | "--tw-mask-radial-to-position"
        | "--tw-mask-top-from-position"
        | "--tw-mask-top-to-position"
        | "--tw-mask-right-from-position"
        | "--tw-mask-right-to-position"
        | "--tw-mask-bottom-from-position"
        | "--tw-mask-bottom-to-position"
        | "--tw-mask-left-from-position"
        | "--tw-mask-left-to-position" => Some("translate"),
        "--tw-drop-shadow" | "--tw-drop-shadow-size" => Some("box-shadow"),
        "--tw-shadow-alpha"
        | "--tw-inset-shadow-alpha"
        | "--tw-text-shadow-alpha"
        | "--tw-drop-shadow-alpha" => Some("opacity"),
        "--tw-ring-offset-width" => Some("border-width"),
        "--tw-content" => Some("content"),
        _ => None,
    }
}

fn check_tw_keyword_slot(
    tw_prop: &str,
    val: &str,
    allowed: &[&str],
    suggestion: &'static str,
) -> Result<(), CapabilityError> {
    if value_has_top_level_semicolon(val) {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "Tailwind internal slot value cannot contain a top-level `;`",
                suggestion,
            },
        ));
    }
    let parsed = parse_value(val).map_err(|_| {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "invalid Tailwind internal keyword slot value",
                suggestion,
            },
        )
    })?;
    fn value_ok(v: &zenui_css::value::CssValue, allowed: &[&str], top_level: bool) -> bool {
        match v {
            zenui_css::value::CssValue::Wide(_) => top_level,
            zenui_css::value::CssValue::Ident(kw) => {
                allowed.iter().any(|a| kw.eq_ignore_ascii_case(a))
            }
            zenui_css::value::CssValue::Var { fallback, .. } => fallback
                .as_deref()
                .is_none_or(|fb| value_ok(fb, allowed, false)),
            _ => false,
        }
    }
    if value_ok(&parsed, allowed, true) {
        Ok(())
    } else {
        Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "unsupported keyword in Tailwind internal slot",
                suggestion,
            },
        ))
    }
}

/// 将表达式中可达的 `var(--name, <fallback>)` 按 `O(N)` 线性展开为其 `<fallback>` 记号流
/// （无回退的 `var(--name)` 原样保留），并通过 `zenui_css::lexer::render_tokens_raw` 规范序列化
/// 以保真十六进制转义、反斜杠换行与记号邻接边界；若未包含任何带回退的 `var()` 则返回 `Ok(None)`。
///
/// 预计算配对括号跳转表后单遍遍历记号流，每个记号仅访问常数次（严格 `O(N)` 时间与空间）；
/// 若任意展开中的 `var()` 存在空/纯空白回退、括号不配对或超过嵌套深度上限，返回 `Err`。
fn expand_var_fallbacks_linear(input: &str) -> Result<Option<String>, &'static str> {
    let tokens = tokenize(input).map_err(|_| "invalid Tailwind color slot value")?;
    if !tokens
        .iter()
        .any(|st| matches!(&st.token, CssToken::Function(name) if name.eq_ignore_ascii_case("var")))
    {
        return Ok(None);
    }

    let mut matching_close = vec![usize::MAX; tokens.len()];
    let mut stack: Vec<(usize, u8)> = Vec::new();
    for (idx, st) in tokens.iter().enumerate() {
        match st.token {
            CssToken::Function(_) | CssToken::LeftParen => stack.push((idx, 0)),
            CssToken::LeftBracket => stack.push((idx, 1)),
            CssToken::LeftBrace => stack.push((idx, 2)),
            CssToken::RightParen => {
                let (open, kind) = stack
                    .pop()
                    .ok_or("unbalanced brackets in Tailwind color slot")?;
                if kind != 0 {
                    return Err("mismatched brackets in Tailwind color slot");
                }
                matching_close[open] = idx;
            }
            CssToken::RightBracket => {
                let (open, kind) = stack
                    .pop()
                    .ok_or("unbalanced brackets in Tailwind color slot")?;
                if kind != 1 {
                    return Err("mismatched brackets in Tailwind color slot");
                }
                matching_close[open] = idx;
            }
            CssToken::RightBrace => {
                let (open, kind) = stack
                    .pop()
                    .ok_or("unbalanced brackets in Tailwind color slot")?;
                if kind != 2 {
                    return Err("mismatched brackets in Tailwind color slot");
                }
                matching_close[open] = idx;
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err("unbalanced brackets in Tailwind color slot");
    }

    fn emit_range(
        tokens: &[SpannedToken],
        matching_close: &[usize],
        start: usize,
        end: usize,
        depth: usize,
        out: &mut Vec<SpannedToken>,
        expanded_any: &mut bool,
    ) -> Result<(), &'static str> {
        if depth > zenui_css::value::MAX_VALUE_DEPTH {
            return Err("exceeded maximum nesting depth in Tailwind color slot");
        }
        let mut i = start;
        while i < end {
            if let CssToken::Function(ref name) = tokens[i].token
                && name.eq_ignore_ascii_case("var")
            {
                let close = matching_close[i];
                if close == usize::MAX || close >= end {
                    return Err("unbalanced `var()` in Tailwind color slot");
                }
                let mut comma = None;
                let mut j = i + 1;
                while j < close {
                    match tokens[j].token {
                        CssToken::Comma => {
                            comma = Some(j);
                            break;
                        }
                        CssToken::Function(_)
                        | CssToken::LeftParen
                        | CssToken::LeftBracket
                        | CssToken::LeftBrace => {
                            let sub_close = matching_close[j];
                            if sub_close == usize::MAX || sub_close >= close {
                                return Err("unbalanced brackets in Tailwind color slot");
                            }
                            j = sub_close + 1;
                        }
                        _ => j += 1,
                    }
                }
                if let Some(comma_idx) = comma {
                    // 使用 `trim_ws_tokens` 剥离首尾空白并保留 `Delim('\\')`/`BadString` 后的非法换行边界。
                    let fb_slice = &tokens[comma_idx + 1..close];
                    let trimmed = trim_ws_tokens(fb_slice);
                    if trimmed.is_empty() {
                        return Err("empty `var()` fallback in Tailwind color slot");
                    }
                    let trim_start = comma_idx
                        + 1
                        + fb_slice
                            .iter()
                            .position(|t| !matches!(t.token, CssToken::Whitespace))
                            .unwrap_or(fb_slice.len());
                    let trim_end = trim_start + trimmed.len();
                    *expanded_any = true;
                    emit_range(
                        tokens,
                        matching_close,
                        trim_start,
                        trim_end,
                        depth + 1,
                        out,
                        expanded_any,
                    )?;
                    i = close + 1;
                    continue;
                }
                out.extend_from_slice(&tokens[i..=close]);
                i = close + 1;
                continue;
            }
            out.push(tokens[i].clone());
            i += 1;
        }
        Ok(())
    }

    let mut out_tokens = Vec::with_capacity(tokens.len());
    let mut expanded_any = false;
    emit_range(
        &tokens,
        &matching_close,
        0,
        tokens.len(),
        0,
        &mut out_tokens,
        &mut expanded_any,
    )?;
    Ok(expanded_any.then(|| render_tokens_raw(&out_tokens)))
}

/// 严格校验单色槽位（如 `--tw-scrollbar-{thumb,track}`）：
/// 先校验原始表达式（允许顶层 CSS 全局关键字，拒绝 `;` / 空值 / 多 token `List` / 顶层 `RawTokens`），
/// 若存在任意 `var(--name, <fallback>)`（含 `rgb()`/`hsl()`/`oklch()`/`color-mix()`/`calc()` 与相对色内嵌回退），
/// 则按 `O(N)` 线性展开全部回退并通过唯一真源 `CapabilityMatrix::check_declaration_css("color", ...)` 校验展开结果
/// （展开后不再允许顶层 CSS 全局关键字或任何残余 `RawTokens`）。
fn check_tw_strict_color_slot(
    tw_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let reject = |reason: &'static str| {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason,
                suggestion: "use a valid CSS color or `var(--name, <color>)`",
            },
        )
    };
    let check_ast_shape = |src: &str,
                           allow_top_wide: bool|
     -> Result<Option<zenui_css::value::CssValue>, CapabilityError> {
        if value_has_top_level_semicolon(src) {
            return Err(reject(
                "Tailwind internal slot value cannot contain a top-level `;`",
            ));
        }
        let parsed = parse_value(src).map_err(|_| reject("invalid Tailwind color slot value"))?;
        match &parsed {
            zenui_css::value::CssValue::Empty
            | zenui_css::value::CssValue::RawTokens(_)
            | zenui_css::value::CssValue::List { .. } => Err(reject(
                "invalid or multi-token value in Tailwind color slot",
            )),
            zenui_css::value::CssValue::Wide(_) => {
                if allow_top_wide {
                    Ok(None)
                } else {
                    Err(reject(
                        "CSS-wide keyword is not allowed inside `var()` fallback",
                    ))
                }
            }
            _ => Ok(Some(parsed)),
        }
    };
    let reject_nested_raw_tokens =
        |parsed: &zenui_css::value::CssValue| -> Result<(), CapabilityError> {
            walk_css_value_exhaustive(
                parsed,
                &mut |sub| {
                    if matches!(sub, zenui_css::value::CssValue::RawTokens(_)) {
                        return Err(reject("malformed token in Tailwind color slot"));
                    }
                    Ok(())
                },
                &mut |_name, _fb| Ok(()),
            )
        };

    let Some(parsed_orig) = check_ast_shape(val, true)? else {
        return Ok(());
    };
    let expanded = expand_var_fallbacks_linear(val).map_err(reject)?;
    if expanded.is_none() {
        reject_nested_raw_tokens(&parsed_orig)?;
    }
    check_tw_slot_as_property(tw_prop, "color", val, matrix)?;
    if let Some(exp) = expanded {
        // 展开后全部 `var()` 回退已落入真实外层上下文（含相对色 `calc(r * 0.5)` 等），
        // 此时对展开结果的任何顶层 `Wide`、残余 `RawTokens` 与非法颜色均严格拒收。
        let Some(parsed_exp) = check_ast_shape(&exp, false)? else {
            return Err(reject(
                "CSS-wide keyword is not allowed inside `var()` fallback",
            ));
        };
        reject_nested_raw_tokens(&parsed_exp)?;
        check_tw_slot_as_property(tw_prop, "color", &exp, matrix)?;
    }
    Ok(())
}

fn check_tw_gradient_slot(
    tw_prop: &str,
    val: &str,
    allow_prelude: bool,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    if value_has_top_level_semicolon(val) {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "Tailwind internal slot value cannot contain a top-level `;`",
                suggestion: "provide a valid CSS gradient value without `;`",
            },
        ));
    }
    let trimmed = trim_js(val);
    if trimmed.eq_ignore_ascii_case("initial") {
        return Ok(());
    }
    let reject = || {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "invalid or unsupported gradient expression in Tailwind gradient slot",
                suggestion: "use a valid CSS gradient direction, angle, shape/position, color space, or stop list",
            },
        )
    };
    let probe_gradient_expr = |expr: &str, prelude_ok: bool| -> bool {
        let e = trim_js(expr);
        if e.is_empty() {
            return false;
        }
        let mut probes = Vec::with_capacity(if prelude_ok { 6 } else { 3 });
        if prelude_ok {
            probes.push(format!("linear-gradient({e}, red, blue)"));
            probes.push(format!("radial-gradient({e}, red, blue)"));
            probes.push(format!("conic-gradient({e}, red, blue)"));
        }
        probes.push(format!("linear-gradient({e})"));
        probes.push(format!("radial-gradient({e})"));
        probes.push(format!("conic-gradient({e})"));
        probes
            .iter()
            .any(|p| matrix.check_declaration_css("background-image", p).is_ok())
    };
    // 闭默认穷举递归扫描全部 `CssValue` / `CalcExpr` / `CssColor` 子树：禁止任意位置出现
    // `RawTokens`、`url()` / `image-set()` / `cross-fade()` / `element()` / `paint()`，并校验所有嵌套回退。
    let parsed = parse_value(trimmed).map_err(|_| reject())?;
    walk_css_value_exhaustive(
        &parsed,
        &mut |node| match node {
            zenui_css::value::CssValue::RawTokens(_) => Err(reject()),
            zenui_css::value::CssValue::Function { name, .. }
                if matches!(
                    name.to_ascii_lowercase().as_str(),
                    "url" | "image-set" | "-webkit-image-set" | "cross-fade" | "element" | "paint"
                ) =>
            {
                Err(reject())
            }
            _ => Ok(()),
        },
        &mut |name, fallback_raw| {
            if matches!(
                name,
                "--tw-gradient-position" | "--tw-gradient-stops" | "--tw-gradient-via-stops"
            ) && let Some(fb) = fallback_raw
            {
                let fb_trimmed = trim_js(fb);
                if !fb_trimmed.is_empty()
                    && !fb_trimmed.eq_ignore_ascii_case("initial")
                    && !probe_gradient_expr(fb_trimmed, name == "--tw-gradient-position")
                {
                    return Err(reject());
                }
            }
            Ok(())
        },
    )?;
    if probe_gradient_expr(trimmed, allow_prelude) {
        Ok(())
    } else {
        Err(reject())
    }
}

/// 校验 S05/S09 `--tw-*` 滤镜与背景滤镜组合槽（放行 `blur-none` / `backdrop-blur-none` /
/// `drop-shadow-none` 发出的纯空白清除值，其余非空值直接委托 `filter`/`backdrop-filter`
/// 能力校验器并递归拦截嵌套 `url()` 与非法 `--tw-drop-shadow-color` 回退）。
fn check_tw_filter_slot(
    tw_prop: &str,
    target_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    if value_has_top_level_semicolon(val) {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "Tailwind internal slot value cannot contain a top-level `;`",
                suggestion: "provide a valid CSS filter value without embedded `;`",
            },
        ));
    }
    let trimmed = trim_js(val);
    if trimmed.is_empty() {
        return Ok(());
    }
    check_tw_slot_as_property(tw_prop, target_prop, trimmed, matrix)?;
    let reject = || {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "malformed or unsupported filter value in Tailwind slot",
                suggestion: "use a valid CSS filter function or `var(...)` expression",
            },
        )
    };
    let parsed = parse_value(trimmed).map_err(|_| reject())?;
    walk_css_value_exhaustive(
        &parsed,
        &mut |node| match node {
            zenui_css::value::CssValue::RawTokens(_) => Err(reject()),
            zenui_css::value::CssValue::Function { name, .. }
                if name.eq_ignore_ascii_case("url") =>
            {
                Err(CapabilityError::new(
                    format!("{tw_prop}: {val}"),
                    CapabilityStatus::Unsupported {
                        reason: "SVG `url()` filter references are outside ZenUI's 2D desktop rendering model",
                        suggestion: "use standard CSS filter functions instead",
                    },
                ))
            }
            _ => Ok(()),
        },
        &mut |name, fallback_raw| {
            if name == "--tw-drop-shadow-color"
                && let Some(fb) = fallback_raw
            {
                let fb_trimmed = trim_js(fb);
                if !fb_trimmed.is_empty() && !fb_trimmed.eq_ignore_ascii_case("initial") {
                    check_tw_slot_as_property(tw_prop, "color", fb_trimmed, matrix)?;
                }
            }
            Ok(())
        },
    )
}

pub(super) fn check_tw_shadow_color_fallbacks(
    tw_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let reject = || {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "malformed or unsupported shadow value in Tailwind slot",
                suggestion: "use a valid CSS shadow color or `var(...)` expression",
            },
        )
    };
    let parsed = parse_value(val).map_err(|_| reject())?;
    walk_css_value_exhaustive(
        &parsed,
        &mut |node| {
            if matches!(node, zenui_css::value::CssValue::RawTokens(_)) {
                return Err(reject());
            }
            Ok(())
        },
        &mut |name, fallback_raw| {
            if matches!(
                name,
                "--tw-shadow-color"
                    | "--tw-inset-shadow-color"
                    | "--tw-text-shadow-color"
                    | "--tw-ring-color"
                    | "--tw-inset-ring-color"
                    | "--tw-ring-offset-color"
            ) && let Some(fb) = fallback_raw
            {
                let trimmed = trim_js(fb);
                if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("initial") {
                    check_tw_slot_as_property(tw_prop, "color", trimmed, matrix)?;
                }
            }
            Ok(())
        },
    )
}

/// 穷举遍历 `CssValue` / `CssColor` / `CalcExpr` 全部变体（无通配符兜底），防止嵌套在
/// `calc()` 或 `color-mix()`/`rgb()`/`hsl()`/`oklch()` 内的 `var()` 回退绕过能力门禁。
pub(crate) fn walk_css_value_exhaustive<E>(
    node: &zenui_css::value::CssValue,
    on_value: &mut impl FnMut(&zenui_css::value::CssValue) -> Result<(), E>,
    on_var: &mut impl FnMut(&str, Option<&str>) -> Result<(), E>,
) -> Result<(), E> {
    use zenui_css::value::CssValue;
    on_value(node)?;
    match node {
        CssValue::Empty
        | CssValue::Wide(_)
        | CssValue::Ident(_)
        | CssValue::String(_)
        | CssValue::Number(_)
        | CssValue::Percentage(_)
        | CssValue::Dimension { .. }
        | CssValue::Ratio { .. }
        | CssValue::Delim(_)
        | CssValue::Hash(_)
        | CssValue::RawTokens(_) => Ok(()),
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            walk_css_value_exhaustive(inner, on_value, on_var)
        }
        CssValue::Function { args, .. } | CssValue::List { items: args, .. } => {
            for child in args {
                walk_css_value_exhaustive(child, on_value, on_var)?;
            }
            Ok(())
        }
        CssValue::Var {
            name,
            fallback,
            fallback_raw,
        } => {
            on_var(name.as_str(), fallback_raw.as_deref())?;
            if let Some(fb) = fallback.as_deref() {
                walk_css_value_exhaustive(fb, on_value, on_var)?;
            }
            Ok(())
        }
        CssValue::Calc(expr) => walk_calc_expr_exhaustive(expr, on_value, on_var),
        CssValue::Color(color) => walk_css_color_exhaustive(color, on_value, on_var),
    }
}

fn walk_css_color_exhaustive<E>(
    color: &zenui_css::value::CssColor,
    on_value: &mut impl FnMut(&zenui_css::value::CssValue) -> Result<(), E>,
    on_var: &mut impl FnMut(&str, Option<&str>) -> Result<(), E>,
) -> Result<(), E> {
    use zenui_css::value::CssColor;
    match color {
        CssColor::Hex(_)
        | CssColor::Named { .. }
        | CssColor::CurrentColor(_)
        | CssColor::System { .. }
        | CssColor::WebkitLink { .. } => Ok(()),
        CssColor::Rgb { r, g, b, alpha } => {
            walk_css_value_exhaustive(r, on_value, on_var)?;
            walk_css_value_exhaustive(g, on_value, on_var)?;
            walk_css_value_exhaustive(b, on_value, on_var)?;
            if let Some(a) = alpha.as_deref() {
                walk_css_value_exhaustive(a, on_value, on_var)?;
            }
            Ok(())
        }
        CssColor::Hsl { h, s, l, alpha, .. } => {
            walk_css_value_exhaustive(h, on_value, on_var)?;
            walk_css_value_exhaustive(s, on_value, on_var)?;
            walk_css_value_exhaustive(l, on_value, on_var)?;
            if let Some(a) = alpha.as_deref() {
                walk_css_value_exhaustive(a, on_value, on_var)?;
            }
            Ok(())
        }
        CssColor::Oklch { l, c, h, alpha } => {
            walk_css_value_exhaustive(l, on_value, on_var)?;
            walk_css_value_exhaustive(c, on_value, on_var)?;
            walk_css_value_exhaustive(h, on_value, on_var)?;
            if let Some(a) = alpha.as_deref() {
                walk_css_value_exhaustive(a, on_value, on_var)?;
            }
            Ok(())
        }
        CssColor::ColorMix { left, right, .. } => {
            walk_css_value_exhaustive(&left.color, on_value, on_var)?;
            if let Some(pct) = left.percentage.as_ref() {
                walk_css_value_exhaustive(pct, on_value, on_var)?;
            }
            walk_css_value_exhaustive(&right.color, on_value, on_var)?;
            if let Some(pct) = right.percentage.as_ref() {
                walk_css_value_exhaustive(pct, on_value, on_var)?;
            }
            Ok(())
        }
    }
}

fn walk_calc_expr_exhaustive<E>(
    expr: &zenui_css::value::CalcExpr,
    on_value: &mut impl FnMut(&zenui_css::value::CssValue) -> Result<(), E>,
    on_var: &mut impl FnMut(&str, Option<&str>) -> Result<(), E>,
) -> Result<(), E> {
    use zenui_css::value::{CalcExpr, CalcMathArg};
    match expr {
        CalcExpr::Number(_)
        | CalcExpr::Const(_)
        | CalcExpr::Percentage(_)
        | CalcExpr::Dimension { .. }
        | CalcExpr::SizeKeyword => Ok(()),
        CalcExpr::Var {
            name,
            fallback,
            fallback_raw,
        } => {
            on_var(name.as_str(), fallback_raw.as_deref())?;
            if let Some(fb) = fallback.as_deref() {
                walk_css_value_exhaustive(fb, on_value, on_var)?;
            }
            Ok(())
        }
        CalcExpr::Neg(inner) => walk_calc_expr_exhaustive(inner, on_value, on_var),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) | CalcExpr::Div(a, b) => {
            walk_calc_expr_exhaustive(a, on_value, on_var)?;
            walk_calc_expr_exhaustive(b, on_value, on_var)
        }
        CalcExpr::Min(args) | CalcExpr::Max(args) => {
            for arg in args {
                walk_calc_expr_exhaustive(arg, on_value, on_var)?;
            }
            Ok(())
        }
        CalcExpr::Clamp(a, b, c) => {
            walk_calc_expr_exhaustive(a, on_value, on_var)?;
            walk_calc_expr_exhaustive(b, on_value, on_var)?;
            walk_calc_expr_exhaustive(c, on_value, on_var)
        }
        CalcExpr::MathFn { args, .. } => {
            for arg in args {
                match arg {
                    CalcMathArg::Keyword(_) => {}
                    CalcMathArg::Expr(inner) => walk_calc_expr_exhaustive(inner, on_value, on_var)?,
                }
            }
            Ok(())
        }
    }
}

pub(crate) fn check_tw_slot_as_property(
    tw_prop: &str,
    target_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    if value_has_top_level_semicolon(val) {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "Tailwind internal slot value cannot contain a top-level `;`",
                suggestion: "provide a single valid CSS value without embedded `;`",
            },
        ));
    }
    matrix
        .check_declaration_css(target_prop, val)
        .map_err(|err| {
            if matches!(err.status, CapabilityStatus::Unsupported { .. }) {
                CapabilityError::new(format!("{tw_prop}: {val}"), err.status)
            } else {
                err
            }
        })
}

pub(crate) fn check_single_axis_tw_value(
    tw_prop: &str,
    target_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let parsed = parse_value(val).map_err(|_| {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "malformed value in 2D transform axis utility",
                suggestion: "use a valid single-axis CSS length/percentage or number/percentage",
            },
        )
    })?;
    if matches!(
        parsed,
        zenui_css::value::CssValue::Empty | zenui_css::value::CssValue::List { .. }
    ) || matches!(
        &parsed,
        zenui_css::value::CssValue::Ident(kw) if kw.eq_ignore_ascii_case("none")
    ) {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "single-axis 2D transform utility accepts one scalar component (not `none`)",
                suggestion: "provide one length/percentage for `translate-*`, one number/percentage for `scale-*`, or use `translate-none`/`scale-none`",
            },
        ));
    }
    matrix.check_declaration_css(target_prop, val)
}

pub(crate) use crate::utility_capability_datatypes::check_utility_data_type_hints;

/// 将规范化后的任意变体选择器（如 `&:is(.foo)`、`&:is(&.a)`、`&:hover`、`& > view`、`.a &`）
/// 还原为与 Tailwind 4.3.5 一致的可嵌入 `:has(...)`/`:not(...)`/`:where(...)` 内层选择器文本：
/// 对应 Tailwind 4.3.5 复合变体对内层任意选择器的 `&` 改写（供 `CURRENT` 能力校验与下沉路径保持一致）：
/// - 若整体形如 `&:is(<inner>)`，先剥去外层 `&:is(...)`；
/// - 复用 [`crate::lower_selector::strip_amp_for_compound`] 按字面将全部 `&` 替换为 `*` 并剥去前导冗余 `*+`。
pub(crate) fn unwrap_compound_arbitrary_selector(selector: &str) -> std::borrow::Cow<'_, str> {
    let body = if let Some(rest) = selector.strip_prefix("&:is(")
        && rest.ends_with(')')
        && crate::candidate::is_single_paren_group(&selector[4..])
    {
        &rest[..rest.len() - 1]
    } else {
        selector
    };
    if !body.contains('&') && !body.contains('*') {
        return std::borrow::Cow::Borrowed(body);
    }
    std::borrow::Cow::Owned(crate::lower_selector::strip_amp_for_compound(body))
}

pub(crate) use crate::lower_selector::normalize_arbitrary_variant_for_check;

/// 对应 Tailwind 4.3.5 `Qe(e)`：从 UTF-16 码元偏移 5 起扫描首个 `' '` / `'\t'` / `'('` 拆分
/// `(name, params)` 并对两侧执行 ECMA-262 `trim_js`，同时返回原始 UTF-8 拆分偏移供主题函数展开重建。
pub(crate) fn split_at_rule_qe(selector: &str) -> Option<(&str, &str, usize)> {
    if !selector.starts_with('@') {
        return None;
    }
    let mut utf16_idx = 0usize;
    let mut split_at = selector.len();
    for (byte_idx, ch) in selector.char_indices() {
        if utf16_idx >= 5 && matches!(ch, ' ' | '\t' | '(') {
            split_at = byte_idx;
            break;
        }
        utf16_idx += ch.len_utf16();
    }
    let name = trim_js(&selector[..split_at]);
    let params = trim_js(&selector[split_at..]);
    Some((name, params, split_at))
}

/// 将任意 `[@...]` 变体按 Tailwind 4.3.5 `Qe(selector)` 序列化格式重建为规范前奏文本，
/// 使编译与能力门禁共用同一 ECMA-262 `trim_js` 拆分真源（同时保留 CSS 注释/转义词法识别）。
pub(crate) fn format_arbitrary_at_rule_qe(selector: &str) -> Option<String> {
    let (name, params, _) = split_at_rule_qe(selector)?;
    if params.is_empty() {
        Some(name.to_owned())
    } else {
        Some(format!("{name} {params}"))
    }
}

/// 对应 Tailwind 4.3.5 `not` 复合变体的 at-rule 前奏取反变换：
/// 按 `not_depth` 逐层切换 `@media`/`@supports` 的前导 `not ` 或 `@container` 的 `<name>? not (...)`，
/// 使 `not-[@media(width>=1px)_and_(height>=1px)]`、`not-supports-[(a)_and_(b)]` 与会被展开为非法
/// `@media not only screen` 的 `not-[@media_only_screen]` 均按真实下沉后的 CSS 前奏接受校验与求值。
pub(crate) fn toggle_not_at_rule_prelude(kw: &str, params: &str, not_depth: usize) -> String {
    let mut cur = params.to_owned();
    for _ in 0..not_depth {
        if kw == "container" {
            cur = toggle_not_container_params(&cur);
        } else {
            let trimmed = trim_js(&cur);
            let parts = crate::candidate::split_top_level(trimmed, ' ');
            if parts.first().copied() == Some("not") {
                cur = parts[1..].join(" ");
            } else {
                cur = format!("not {trimmed}");
            }
        }
    }
    cur
}

fn toggle_not_container_params(raw: &str) -> String {
    let trimmed = trim_js(raw);
    let mut ast = FlatValueAst::parse(trimmed, UnmatchedCloseParen::DiscardWordAndParen);
    let is_fn = |ast: &FlatValueAst, idx: usize| {
        ast.roots
            .get(idx)
            .is_some_and(|&id| matches!(ast.nodes[id], FlatValueNode::Function { .. }))
    };
    fn word_at(ast: &FlatValueAst, idx: usize) -> Option<&str> {
        let &id = ast.roots.get(idx)?;
        match &ast.nodes[id] {
            FlatValueNode::Word(w) => Some(w.as_str()),
            _ => None,
        }
    }
    // 对齐 Tailwind 4.3.5 `@container` 取反分支 1/5：回退到 `not ${m}` 时保留未裁剪原串 `raw`，
    // 使 `not-@md/[\u{00A0}--theme(--missing)]` 保留前导 `\u{00A0}` 而不触发后续 `Me()` 误展开。
    if is_fn(&ast, 0) {
        return format!("not {raw}");
    }
    if ast.roots.len() >= 3 && word_at(&ast, 0) == Some("not") && is_fn(&ast, 2) {
        ast.roots.drain(0..2);
        let mut out = String::with_capacity(trimmed.len());
        ast.serialize_into(&mut out);
        return out;
    }
    if ast.roots.len() >= 5
        && word_at(&ast, 0).is_some()
        && word_at(&ast, 2) == Some("not")
        && is_fn(&ast, 4)
    {
        ast.roots.drain(2..4);
        let mut out = String::with_capacity(trimmed.len());
        ast.serialize_into(&mut out);
        return out;
    }
    if ast.roots.len() >= 3 && matches!(word_at(&ast, 0), Some(w) if w != "not") && is_fn(&ast, 2) {
        let sep_id = ast.nodes.len();
        ast.nodes.push(FlatValueNode::Separator(" ".to_owned()));
        let not_id = ast.nodes.len();
        ast.nodes.push(FlatValueNode::Word("not".to_owned()));
        ast.roots.splice(1..1, [sep_id, not_id]);
        let mut out = String::with_capacity(trimmed.len() + 4);
        ast.serialize_into(&mut out);
        return out;
    }
    format!("not {raw}")
}

/// 变体下沉为条件 at-rule 时的来源类别，供能力校验区分通用任意前奏与单特性断点/容器前奏。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AtRuleVariantSource {
    /// 任意 `[@...]` 变体（仅当字节 0 为 `'@'`）。
    Arbitrary,
    /// `supports-*` 功能变体。
    SupportsFunctional,
    /// 静态断点与 `min-*`/`max-*` 功能变体（单特性 `@media` 长度约束）。
    BreakpointMedia,
    /// `@*`/`@min-*`/`@max-*` 功能变体（单特性 `@container` 长度约束）。
    ContainerFunctional,
}

/// 变体经历完整 Tailwind 4.3.5 管线（`applyVariant` → 逐层 `not` 取反 → `Me()` 主题展开）
/// 后的规范 at-rule 快照，作为编译期展开、`@supports` 静态求值与能力门禁的唯一真源。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoweredVariantAtRule {
    /// 原始 at-rule 名称（保留精确大小写、注释与 CSS 转义，如 `"@media"`、`"@MEDIA"`、`"@supports/*x*/"`）。
    pub(crate) name: String,
    /// 最终 CSS 前奏参数文本（已按上游顺序完成 `not` 取反与主题函数展开）。
    pub(crate) params: String,
    /// `supports-*` 原始值在包装前是否存在词法错误、失衡分隔符或顶层 `;`。
    pub(crate) raw_invalid: bool,
    /// 外层是否存在至少一层 `not-*` 复合变体。
    pub(crate) negated: bool,
    /// 能力诊断展示的源变体标签。
    pub(crate) label: String,
    /// 来源变体类别。
    pub(crate) source: AtRuleVariantSource,
}

/// 按 Tailwind 4.3.5 管线顺序下沉单个变体的条件 at-rule 前奏：
/// 1. 剥离外层无修饰 `not-*` 复合层（遇到非 `not` 复合层或带修饰符的 `not` 返回 `Ok(None)`）；
/// 2. 执行 `applyVariant`（`Ge()`）：仅字节 0 为 `'@'` 的 `Variant::Arbitrary` 按 `Qe()` 拆分，
///    `supports-*` 执行原始包装与运算符规范化，断点与 `@*` 容器变体装配基础 `@media`/`@container` 前奏；
/// 3. 若外层含 `not`：仅允许精确小写 `@media`/`@supports`/`@container`，逐层拒绝顶层逗号并执行取反；
/// 4. 若提供 `theme` 且规则名为精确小写 `@media`/`@custom-media`/`@container`/`@supports`，
///    执行 `Me()` 主题函数展开；失败返回 `Err(())`。
pub(crate) fn lower_variant_at_rule(
    variant: &Variant,
    lookup: VariantThresholdLookup<'_>,
    theme: Option<&ThemeLookup>,
) -> Result<Option<LoweredVariantAtRule>, ()> {
    let mut cur = variant;
    let mut not_depth = 0usize;
    while let Variant::Compound {
        root,
        variant: inner,
        modifier,
    } = cur
    {
        if root != "not" || modifier.is_some() {
            return Ok(None);
        }
        not_depth += 1;
        cur = inner.as_ref();
    }

    let (name, mut params, raw_invalid, label, source) = match cur {
        Variant::Arbitrary {
            selector,
            relative: false,
        } => {
            let Some((raw_name, raw_params, _)) = split_at_rule_qe(selector) else {
                return Ok(None);
            };
            (
                raw_name.to_owned(),
                raw_params.to_owned(),
                false,
                format!("[{selector}]"),
                AtRuleVariantSource::Arbitrary,
            )
        }
        Variant::Functional {
            root,
            value: Some(val),
            modifier: None,
        } if root == "supports" => {
            let (raw_invalid, formatted) = format_raw_supports_for_expansion(val);
            let label = match val.kind {
                VariantValueKind::Named => format!("supports-{}", val.value),
                VariantValueKind::Arbitrary => format!("supports-[{}]", val.value),
            };
            (
                "@supports".to_owned(),
                formatted,
                raw_invalid,
                label,
                AtRuleVariantSource::SupportsFunctional,
            )
        }
        Variant::Functional {
            root,
            value: Some(val),
            modifier: None,
        } if root == "min" || root == "max" => {
            let len = match val.kind {
                VariantValueKind::Arbitrary => val.value.as_str(),
                VariantValueKind::Named => {
                    let Some(resolved) = lookup.breakpoint_value(&val.value) else {
                        return Ok(None);
                    };
                    resolved
                }
            };
            let op = if root == "min" { ">=" } else { "<" };
            let label = match val.kind {
                VariantValueKind::Named => format!("{root}-{}", val.value),
                VariantValueKind::Arbitrary => format!("{root}-[{}]", val.value),
            };
            (
                "@media".to_owned(),
                format!("(width {op} {len})"),
                false,
                label,
                AtRuleVariantSource::BreakpointMedia,
            )
        }
        Variant::Static { root } => {
            let Some(threshold) = lookup.static_breakpoint_value(root) else {
                return Ok(None);
            };
            (
                "@media".to_owned(),
                format!("(width >= {threshold})"),
                false,
                format!("{root}:"),
                AtRuleVariantSource::BreakpointMedia,
            )
        }
        Variant::Functional {
            root,
            value: Some(val),
            modifier,
        } if matches!(root.as_str(), "@" | "@min" | "@max") => {
            let len = match val.kind {
                VariantValueKind::Arbitrary => val.value.as_str(),
                VariantValueKind::Named => {
                    let Some(resolved) = lookup.container_value(&val.value) else {
                        return Ok(None);
                    };
                    resolved
                }
            };
            let op = if root == "@max" { "<" } else { ">=" };
            let raw_params = match modifier {
                Some(m) => format!("{} (width {op} {len})", m.value),
                None => format!("(width {op} {len})"),
            };
            let base_label = match val.kind {
                VariantValueKind::Named => format!("{root}-{}", val.value),
                VariantValueKind::Arbitrary => format!("{root}-[{}]", val.value),
            };
            let label = match modifier {
                Some(m) => format!("{base_label}/{}", m.value),
                None => base_label,
            };
            (
                "@container".to_owned(),
                raw_params,
                false,
                label,
                AtRuleVariantSource::ContainerFunctional,
            )
        }
        _ => return Ok(None),
    };

    if not_depth > 0 {
        let kw = match name.as_str() {
            "@media" => "media",
            "@supports" => "supports",
            "@container" => "container",
            _ => return Err(()),
        };
        for _ in 0..not_depth {
            if split_top_level(&params, ',').len() > 1 {
                return Err(());
            }
            params = toggle_not_at_rule_prelude(kw, &params, 1);
        }
    }

    if let Some(theme) = theme
        && matches!(
            name.as_str(),
            "@media" | "@custom-media" | "@container" | "@supports"
        )
    {
        params = expand_theme_functions_in_at_rule(theme, &params).ok_or(())?;
    }

    Ok(Some(LoweredVariantAtRule {
        name,
        params,
        raw_invalid,
        negated: not_depth > 0,
        label,
        source,
    }))
}

/// 判断任意 `supports-[...]` 条件是否匹配 Tailwind 4.3.5 的 `/^[\w-]*\s*\(/`。
pub(crate) fn starts_with_supports_fn_or_paren(s: &str) -> bool {
    let rest = s.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    crate::ecma::trim_js_start(rest).starts_with('(')
}

/// 对应 Tailwind 4.3.5 `supports` 变体的 `Y(m)`/`B(h)` 运算符规范化：
/// 经 `FlatValueAst` 遍历全部函数节点，跳过 `selector(...)` 子树，把独立函数 `and(` / `or(` /
/// `not(` 改写为 ` and (` / ` or (` / ` not (`；未改写时按上游 `f ? B(h) : m` 原样返回。
pub(crate) fn normalize_supports_condition_operators(raw: &str) -> String {
    let mut ast = FlatValueAst::parse(raw, UnmatchedCloseParen::DiscardWordAndParen);
    let mut changed = false;
    let mut work: Vec<usize> = ast.roots.iter().rev().copied().collect();
    while let Some(id) = work.pop() {
        if let FlatValueNode::Function {
            value, children, ..
        } = &mut ast.nodes[id]
        {
            if value == "selector" {
                continue;
            }
            if matches!(value.as_str(), "and" | "or" | "not") {
                changed = true;
                *value = format!(" {value} ");
            }
            for &cid in children.iter().rev() {
                work.push(cid);
            }
        }
    }
    if !changed {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len() + 8);
    ast.serialize_into(&mut out);
    out
}

/// 对应 Tailwind 4.3.5 `Qi(e)`：为 `data-*`/`aria-*` 属性选择器等号右侧自动补引号（保留 `i`/`s` 大小写标记）。
pub(crate) fn quote_attr_value(raw: &str) -> String {
    if !raw.contains('=') {
        return raw.to_owned();
    }
    let parts = split_top_level(raw, '=');
    let first = parts[0];
    let rest_joined = parts[1..].join("=");
    let rest = trim_js(&rest_joined);
    if rest.starts_with('\'') || rest.starts_with('"') {
        return raw.to_owned();
    }
    let bytes = rest.as_bytes();
    if bytes.len() > 1
        && bytes[bytes.len() - 2] == b' '
        && matches!(bytes[bytes.len() - 1], b'i' | b'I' | b's' | b'S')
    {
        let flag = char::from(bytes[bytes.len() - 1]);
        let val = &rest[..rest.len() - 2];
        return format!("{first}=\"{val}\" {flag}");
    }
    format!("{first}=\"{rest}\"")
}

/// 将 `data-*` / `aria-*` 功能变体按 Tailwind 4.3.5 规则格式化为属性选择器片段
/// （`data-*` 与任意 `aria-[…]` 经 `Qi()` 自动补引号，命名 `aria-*` 展开为 `[aria-<name>="true"]`），
/// 供编译校验与能力门禁共用同一真源。
pub(crate) fn format_data_or_aria_attr_selector(root: &str, val: &VariantValue) -> String {
    if root == "data" {
        format!("[data-{}]", quote_attr_value(&val.value))
    } else if val.kind == VariantValueKind::Arbitrary {
        format!("[aria-{}]", quote_attr_value(&val.value))
    } else {
        format!("[aria-{}=\"true\"]", val.value)
    }
}

/// 在主题函数展开之前，按 Tailwind 4.3.5 `supports` 变体顺序对原始 `VariantValue` 做分隔符检查、
/// `/^[\w-]*\s*\(/` 包装判定与逻辑运算符规范化，返回 `(raw_invalid, formatted_prelude)`。
pub(crate) fn format_raw_supports_for_expansion(val: &VariantValue) -> (bool, String) {
    let raw = val.value.as_str();
    if trim_js(raw).is_empty() {
        return (true, String::new());
    }
    let raw_invalid = match tokenize(raw) {
        Ok(toks) => has_unbalanced_or_top_level_semi(&toks),
        Err(_) => true,
    };
    let formatted = if val.kind == VariantValueKind::Named {
        format!("({raw}: var(--tw))")
    } else if starts_with_supports_fn_or_paren(raw) {
        normalize_supports_condition_operators(raw)
    } else {
        let with_val = if raw.contains(':') {
            raw.to_owned()
        } else {
            format!("{raw}: var(--tw)")
        };
        if with_val.starts_with('(') && with_val.ends_with(')') {
            with_val
        } else {
            format!("({with_val})")
        }
    };
    (raw_invalid, formatted)
}

/// 检查词法流是否存在未配对分隔符、顶层 `;` 或（可选）顶层 `{`。
fn has_unbalanced_or_forbidden_tokens(
    tokens: &[SpannedToken],
    forbid_top_level_brace: bool,
) -> bool {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Delim {
        Paren,
        Bracket,
        Brace,
    }
    let mut stack: Vec<Delim> = Vec::new();
    for tok in tokens {
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(Delim::Paren),
            CssToken::LeftBracket => stack.push(Delim::Bracket),
            CssToken::LeftBrace => {
                if forbid_top_level_brace && stack.is_empty() {
                    return true;
                }
                stack.push(Delim::Brace);
            }
            CssToken::RightParen => {
                if stack.pop() != Some(Delim::Paren) {
                    return true;
                }
            }
            CssToken::RightBracket => {
                if stack.pop() != Some(Delim::Bracket) {
                    return true;
                }
            }
            CssToken::RightBrace => {
                if stack.pop() != Some(Delim::Brace) {
                    return true;
                }
            }
            CssToken::Semicolon if stack.is_empty() => return true,
            _ => {}
        }
    }
    !stack.is_empty()
}

/// 检查原始 `supports-*` 值或 `@property` 描述符词法流是否存在未配对分隔符或顶层 `;`（允许合法自定义属性块如 `--x:{color:red;}`）。
pub(crate) fn has_unbalanced_or_top_level_semi(tokens: &[SpannedToken]) -> bool {
    has_unbalanced_or_forbidden_tokens(tokens, false)
}

/// 检查 at-rule 前奏词法流是否含顶层 `{`/`}`/`;` 或未闭合/错配分隔符。
pub(crate) fn has_forbidden_prelude_tokens(tokens: &[SpannedToken]) -> bool {
    has_unbalanced_or_forbidden_tokens(tokens, true)
}

#[cfg(test)]
#[path = "utility_capability_slots_tests.rs"]
mod tests;

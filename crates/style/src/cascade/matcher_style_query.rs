//! CSS Containment Level 3 `@container style(--custom...)` 样式查询求值器。
//!
//! 在 `CapabilityMatrix::FULL_CASCADE` 下对自定义属性样式查询执行容器作用域的 `var()`
//! 代换、CSS 全局关键字（`initial`/`inherit`/`unset`/`revert`/`revert-layer`）求值、
//! 已注册 `@property` 类型化计算值比对与未注册自定义属性原始空白保真比对。

use std::borrow::Cow;
use std::collections::BTreeMap;

use zenui_css::at_rule::{StyleCondition, StyleFeature};
use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::value::CssWideKeyword;

use super::calc_eval::{CalcContext, computed_line_height_px};
use super::color_eval::ColorEvalCtx;
use super::color_spaces::ExactColor;
use super::computed::{ContainerStyleSnapshot, CustomProps, Inherited, RegisteredProps};
use super::facts::Environment;
use super::matcher_conditions::TriBool;
use super::property::CustomPropId;
use super::property_syntax::validate_syntax_value;
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::resolve_reset::{compute_used_color_scheme, evaluated_color_from_parts};
use super::resolve_var::{
    TokenSafeWriter, find_matching_paren, has_real_var_token, parse_single_wide_keyword,
    split_var_args,
};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::types::ColorRgba;
use super::value::CascadeSystemColor;

/// 被选中查询容器的样式求值上下文（可来自直接父级 [`Inherited`] 或具名/尺寸祖先 [`ContainerStyleSnapshot`]）。
#[derive(Clone, Copy)]
pub(crate) struct StyleContainerContext<'a> {
    pub(crate) custom_props: Option<&'a CustomProps>,
    pub(crate) slots: Option<&'a RegisteredProps>,
    pub(crate) parent_custom_props: Option<&'a CustomProps>,
    pub(crate) parent_slots: Option<&'a RegisteredProps>,
    pub(crate) has_parent: bool,
    pub(crate) font_size_px: f64,
    pub(crate) line_height_px: f64,
    pub(crate) root_font_size_px: f64,
    pub(crate) root_line_height_px: f64,
    pub(crate) outer_cq_w_px: f64,
    pub(crate) outer_cq_h_px: f64,
    pub(crate) color: ColorRgba,
    pub(crate) color_css: Option<&'a str>,
    pub(crate) color_system: Option<CascadeSystemColor>,
    pub(crate) color_exact: Option<ExactColor>,
    pub(crate) color_scheme: Option<&'a str>,
}

impl<'a> StyleContainerContext<'a> {
    pub(crate) fn from_direct_parent(
        inherited: &'a Inherited,
        root_font_size_px: f64,
        root_line_height_px: f64,
        outer_cq_w_px: f64,
        outer_cq_h_px: f64,
    ) -> Self {
        let font_size_px = inherited.font_size.to_f64_px();
        let line_height_px = computed_line_height_px(
            inherited.line_height,
            inherited.line_height_exact,
            font_size_px,
        );
        Self {
            custom_props: inherited.custom_props.as_deref(),
            slots: inherited.parent_slots.as_deref(),
            parent_custom_props: inherited.parent_parent_custom_props.as_deref(),
            parent_slots: inherited.parent_parent_slots.as_deref(),
            has_parent: inherited.parent_has_grandparent,
            font_size_px,
            line_height_px,
            root_font_size_px,
            root_line_height_px,
            outer_cq_w_px,
            outer_cq_h_px,
            color: inherited.color,
            color_css: inherited.color_css.as_deref(),
            color_system: inherited.color_system,
            color_exact: inherited.color_exact,
            color_scheme: inherited.color_scheme.as_deref(),
        }
    }

    pub(crate) fn from_snapshot(
        snap: &'a ContainerStyleSnapshot,
        root_font_size_px: f64,
        root_line_height_px: f64,
        outer_cq_w_px: f64,
        outer_cq_h_px: f64,
    ) -> Self {
        Self {
            custom_props: snap.custom_props.as_deref(),
            slots: snap.slots.as_deref(),
            parent_custom_props: snap.parent_custom_props.as_deref(),
            parent_slots: snap.parent_slots.as_deref(),
            has_parent: snap.has_parent,
            font_size_px: snap.font_size.to_f64_px(),
            line_height_px: snap.line_height_px.to_f64(),
            root_font_size_px,
            root_line_height_px,
            outer_cq_w_px,
            outer_cq_h_px,
            color: snap.color,
            color_css: snap.color_css.as_deref(),
            color_system: snap.color_system,
            color_exact: snap.color_exact,
            color_scheme: snap.color_scheme.as_deref(),
        }
    }
}

/// 迭代求值 `@container style(...)` 条件树（Kleene 三值逻辑）。
pub(crate) fn eval_style_condition(
    cond: &StyleCondition,
    ctx: &StyleContainerContext<'_>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    inherited: &Inherited,
    env: &Environment,
) -> TriBool {
    enum Frame<'a> {
        Eval(&'a StyleCondition),
        Not,
        And(usize),
        Or(usize),
    }
    let mut frames = vec![Frame::Eval(cond)];
    let mut vals: Vec<TriBool> = Vec::new();
    while let Some(frame) = frames.pop() {
        match frame {
            Frame::Eval(node) => match node {
                StyleCondition::Feature(feat) => {
                    vals.push(eval_style_feature(feat, ctx, prop_defs, inherited, env));
                }
                StyleCondition::Not(inner) => {
                    frames.push(Frame::Not);
                    frames.push(Frame::Eval(inner));
                }
                StyleCondition::And(items) => {
                    frames.push(Frame::And(items.len()));
                    for item in items.iter().rev() {
                        frames.push(Frame::Eval(item));
                    }
                }
                StyleCondition::Or(items) => {
                    frames.push(Frame::Or(items.len()));
                    for item in items.iter().rev() {
                        frames.push(Frame::Eval(item));
                    }
                }
            },
            Frame::Not => {
                let v = vals.pop().unwrap_or(TriBool::Unknown);
                vals.push(v.not());
            }
            Frame::And(n) => {
                let start = vals.len().saturating_sub(n);
                let acc = vals.drain(start..).fold(TriBool::True, |acc, v| acc.and(v));
                vals.push(acc);
            }
            Frame::Or(n) => {
                let start = vals.len().saturating_sub(n);
                let acc = vals.drain(start..).fold(TriBool::False, |acc, v| acc.or(v));
                vals.push(acc);
            }
        }
    }
    vals.pop().unwrap_or(TriBool::Unknown)
}

fn build_container_ctxs(
    ctx: &StyleContainerContext<'_>,
    inherited: &Inherited,
    env: &Environment,
) -> (CalcContext, ColorEvalCtx) {
    let calc = CalcContext {
        root_font_size_px: ctx.root_font_size_px,
        elem_font_size_px: ctx.font_size_px,
        root_line_height_px: ctx.root_line_height_px,
        elem_line_height_px: ctx.line_height_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(ctx.outer_cq_w_px),
        container_height_px: Some(ctx.outer_cq_h_px),
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let used_scheme = compute_used_color_scheme(ctx.color_scheme, env.color_scheme);
    let current_color = evaluated_color_from_parts(
        ctx.color,
        ctx.color_css,
        ctx.color_system,
        ctx.color_exact,
        inherited,
        env,
        used_scheme,
    );
    let color_ctx = ColorEvalCtx {
        current_color,
        system_colors: env.system_colors,
        used_color_scheme: used_scheme,
        calc,
    };
    (calc, color_ctx)
}

fn registered_initial_computed(
    reg: &RegisteredProperty,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    let iv = reg.initial_value.as_ref()?;
    if reg.syntax == PropertySyntax::Universal {
        return Some(iv.clone());
    }
    validate_syntax_value(&reg.syntax, iv, calc, color_ctx)
}

fn lookup_container_prop<'a>(
    id: Option<CustomPropId>,
    reg: Option<&RegisteredProperty>,
    ctx: &'a StyleContainerContext<'a>,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<Cow<'a, str>> {
    if let Some(cid) = id {
        if let Some(slots) = ctx.slots
            && let Some(val) = slots.values.get(&cid)
        {
            return val.as_valid().map(Cow::Borrowed);
        }
        if let Some(custom) = ctx.custom_props
            && let Some(val) = custom.values.get(&cid)
        {
            return val.as_valid().map(Cow::Borrowed);
        }
    }
    reg.and_then(|r| registered_initial_computed(r, calc, color_ctx).map(Cow::Owned))
}

fn lookup_parent_prop<'a>(
    id: Option<CustomPropId>,
    reg: Option<&RegisteredProperty>,
    ctx: &'a StyleContainerContext<'a>,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<Cow<'a, str>> {
    if ctx.has_parent
        && let Some(cid) = id
    {
        if let Some(slots) = ctx.parent_slots
            && let Some(val) = slots.values.get(&cid)
        {
            return val.as_valid().map(Cow::Borrowed);
        }
        if let Some(custom) = ctx.parent_custom_props
            && let Some(val) = custom.values.get(&cid)
        {
            return val.as_valid().map(Cow::Borrowed);
        }
    }
    reg.and_then(|r| registered_initial_computed(r, calc, color_ctx).map(Cow::Owned))
}

fn substitute_container_vars(
    input: &str,
    ctx: &StyleContainerContext<'_>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
    depth: usize,
    remaining_steps: &mut usize,
) -> Option<String> {
    if depth > MAX_VAR_DEPTH || input.len() > MAX_VAR_EXPANDED_BYTES {
        return None;
    }
    if !has_real_var_token(input) {
        return Some(input.to_owned());
    }
    let tokens = tokenize(input).ok()?;
    let mut writer = TokenSafeWriter::with_capacity(input.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            if *remaining_steps == 0 {
                return None;
            }
            *remaining_steps -= 1;
            let close_idx = find_matching_paren(&tokens, i)?;
            let inner = &tokens[i + 1..close_idx];
            let (var_name, fallback_raw) = split_var_args(input, inner)?;
            let cid = CustomPropId::lookup_existing(&var_name);
            let reg = cid.and_then(|id| prop_defs.get(&id));
            if let Some(val) = lookup_container_prop(cid, reg, ctx, calc, color_ctx) {
                writer.push_substituted(&val);
            } else {
                let fb = fallback_raw?;
                let expanded_fb = substitute_container_vars(
                    fb,
                    ctx,
                    prop_defs,
                    calc,
                    color_ctx,
                    depth + 1,
                    remaining_steps,
                )?;
                writer.push_substituted(&expanded_fb);
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return None;
            }
            i = close_idx + 1;
            continue;
        }
        let slice = &input[tok.span.offset..tok.span.offset + tok.span.len];
        writer.push_literal(&tok.token, slice);
        if writer.len() > MAX_VAR_EXPANDED_BYTES {
            return None;
        }
        i += 1;
    }
    Some(writer.into_string())
}

fn opt_trimmed_eq(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(lhs), Some(rhs)) => lhs.trim_ascii() == rhs.trim_ascii(),
        (None, None) => true,
        _ => false,
    }
}

fn eval_style_feature(
    feat: &StyleFeature,
    ctx: &StyleContainerContext<'_>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    inherited: &Inherited,
    env: &Environment,
) -> TriBool {
    let StyleFeature::CustomProp { name, value } = feat else {
        return TriBool::Unknown;
    };
    let cid = CustomPropId::lookup_existing(name);
    let reg = cid.and_then(|id| prop_defs.get(&id));
    let (calc, color_ctx) = build_container_ctxs(ctx, inherited, env);
    let cur = lookup_container_prop(cid, reg, ctx, &calc, &color_ctx);

    let Some(rhs_raw) = value.as_deref() else {
        // 布尔样式查询 `style(--x)`：已注册非通用或含初始值属性需与初始值不同；
        // 未注册或无初始值的通用属性存在即匹配（含空值 `--empty: ;`）。
        if let Some(r) = reg {
            let init = registered_initial_computed(r, &calc, &color_ctx);
            if r.syntax == PropertySyntax::Universal && init.is_none() {
                return TriBool::from_bool(cur.is_some());
            }
            return TriBool::from_bool(!opt_trimmed_eq(cur.as_deref(), init.as_deref()));
        }
        return TriBool::from_bool(cur.is_some());
    };

    if let Some(kw) = parse_single_wide_keyword(rhs_raw) {
        let target: Option<Cow<'_, str>> = match kw {
            CssWideKeyword::Initial | CssWideKeyword::Revert | CssWideKeyword::RevertLayer => {
                reg.and_then(|r| registered_initial_computed(r, &calc, &color_ctx).map(Cow::Owned))
            }
            CssWideKeyword::Inherit => lookup_parent_prop(cid, reg, ctx, &calc, &color_ctx),
            CssWideKeyword::Unset => {
                let is_inherited = reg.is_none_or(|r| r.inherits);
                if is_inherited {
                    lookup_parent_prop(cid, reg, ctx, &calc, &color_ctx)
                } else {
                    reg.and_then(|r| {
                        registered_initial_computed(r, &calc, &color_ctx).map(Cow::Owned)
                    })
                }
            }
        };
        return TriBool::from_bool(opt_trimmed_eq(cur.as_deref(), target.as_deref()));
    }

    let mut remaining_steps = MAX_SUBST_STEPS;
    let Some(substituted) = substitute_container_vars(
        rhs_raw,
        ctx,
        prop_defs,
        &calc,
        &color_ctx,
        0,
        &mut remaining_steps,
    ) else {
        return TriBool::False;
    };

    if let Some(r) = reg
        && r.syntax != PropertySyntax::Universal
    {
        let Some(computed_rhs) = validate_syntax_value(&r.syntax, &substituted, &calc, &color_ctx)
        else {
            return TriBool::False;
        };
        return TriBool::from_bool(opt_trimmed_eq(cur.as_deref(), Some(&computed_rhs)));
    }

    TriBool::from_bool(opt_trimmed_eq(cur.as_deref(), Some(&substituted)))
}

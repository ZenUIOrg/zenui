//! CSS Containment Level 3 `@container style(--custom...)` 样式查询求值器。
//!
//! 在 `CapabilityMatrix::FULL_CASCADE` 下对自定义属性样式查询执行容器作用域的 `var()` / `attr()`
//! 代换、CSS 全局关键字（`initial`/`inherit`/`unset`/`revert`/`revert-layer`）求值、
//! 已注册 `@property` 类型化计算值比对与未注册自定义属性原始空白保真比对。

use std::borrow::Cow;
use std::collections::BTreeMap;

use zenui_css_value_parse::at_rule::{StyleCondition, StyleFeature};
use zenui_css_value_parse::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css_value_parse::value::{CssWideKeyword, validate_declaration_value_str};

use super::calc_eval::CalcContext;
use super::color_eval::ColorEvalCtx;
use super::color_spaces::ExactColor;
use super::computed::{CustomProps, Inherited, RegisteredProps};
use super::computed_ancestors::ContainerStyleSnapshot;
use super::facts::{Environment, NodeFacts};
use super::matcher_conditions::TriBool;
use super::property::CustomPropId;
use super::property_syntax::validate_syntax_value;
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::resolve_attr::{
    AttrKind, AttrPrepareOutcome, eval_attr_number_value, eval_attr_unit_value,
    finish_attr_type_syntax, parse_allowed_attr_syntax, parse_attr_header,
    prepare_attr_type_syntax_input, trim_end_css_ws,
};
use super::resolve_reset::{compute_used_color_scheme, evaluated_color_from_parts};
use super::resolve_var::{
    TokenSafeWriter, find_matching_paren, has_real_var_or_attr_token, parse_single_wide_keyword,
    split_var_args, try_escape_css_string_literal_bounded,
};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::types::{ColorRgba, ColorSchemePref};
use super::value::CascadeSystemColor;

/// 查询容器的属性来源：来自快照的属性表，或直接引用元素节点以保留 `id`/`class` 投影。
#[derive(Clone, Copy)]
pub(crate) enum ContainerAttrs<'a> {
    Map(&'a BTreeMap<String, String>),
    Node(&'a NodeFacts),
}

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
    pub(crate) outer_cq_w_is_viewport_fallback: bool,
    pub(crate) outer_cq_h_is_viewport_fallback: bool,
    pub(crate) color: ColorRgba,
    pub(crate) color_css: Option<&'a str>,
    pub(crate) color_system: Option<CascadeSystemColor>,
    pub(crate) color_exact: Option<ExactColor>,
    pub(crate) color_scheme: Option<&'a str>,
    pub(crate) attrs: Option<ContainerAttrs<'a>>,
}

impl<'a> StyleContainerContext<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_direct_parent(
        inherited: &'a Inherited,
        attrs: Option<ContainerAttrs<'a>>,
        (font_size_px, line_height_px): (f64, f64),
        root_font_size_px: f64,
        root_line_height_px: f64,
        outer_cq_w_px: f64,
        outer_cq_h_px: f64,
        (outer_cq_w_is_viewport_fallback, outer_cq_h_is_viewport_fallback): (bool, bool),
    ) -> Self {
        let rare = inherited.rare();
        Self {
            custom_props: inherited.custom_props.as_deref(),
            slots: inherited.parent_slots.as_deref(),
            parent_custom_props: rare.and_then(|r| r.parent_parent_custom_props.as_deref()),
            parent_slots: rare.and_then(|r| r.parent_parent_slots.as_deref()),
            has_parent: inherited.parent_has_grandparent,
            font_size_px,
            line_height_px,
            root_font_size_px,
            root_line_height_px,
            outer_cq_w_px,
            outer_cq_h_px,
            outer_cq_w_is_viewport_fallback,
            outer_cq_h_is_viewport_fallback,
            color: inherited.color,
            color_css: rare.and_then(|r| r.color_css.as_deref()),
            color_system: rare.and_then(|r| r.color_system),
            color_exact: rare.and_then(|r| r.color_exact),
            color_scheme: inherited.color_scheme.as_deref(),
            attrs,
        }
    }

    pub(crate) fn from_snapshot(
        snap: &'a ContainerStyleSnapshot,
        root_font_size_px: f64,
        root_line_height_px: f64,
        outer_cq_w_px: f64,
        outer_cq_h_px: f64,
        (outer_cq_w_is_viewport_fallback, outer_cq_h_is_viewport_fallback): (bool, bool),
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
            outer_cq_w_is_viewport_fallback,
            outer_cq_h_is_viewport_fallback,
            color: snap.color,
            color_css: snap.color_css.as_deref(),
            color_system: snap.color_system,
            color_exact: snap.color_exact,
            color_scheme: snap.color_scheme.as_deref(),
            attrs: snap.attrs.as_deref().map(ContainerAttrs::Map),
        }
    }

    fn attr(&self, name: &str) -> Option<Cow<'a, str>> {
        match self.attrs? {
            ContainerAttrs::Map(map) => {
                if let Some(v) = map.get(name) {
                    return Some(Cow::Borrowed(v.as_str()));
                }
                let lower = name.to_ascii_lowercase();
                map.get(&lower).map(|s| Cow::Borrowed(s.as_str()))
            }
            ContainerAttrs::Node(node) => node.attr(name),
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
        cq_w_is_viewport_fallback: ctx.outer_cq_w_is_viewport_fallback,
        cq_h_is_viewport_fallback: ctx.outer_cq_h_is_viewport_fallback,
        track_viewport_use: true,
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
        system_colors: super::resolve_reset::effective_system_colors(env, used_scheme),
        used_color_scheme: used_scheme,
        calc,
    };
    (calc, color_ctx)
}

struct ContainerEvalCtx<'a> {
    calc: &'a CalcContext,
    color_ctx: &'a ColorEvalCtx,
    env: &'a Environment,
}

fn registered_initial_computed(
    reg: &RegisteredProperty,
    eval_ctx: &ContainerEvalCtx<'_>,
) -> Option<String> {
    let iv = reg.initial_value.as_ref()?;
    if reg.syntax == PropertySyntax::Universal {
        return Some(iv.clone());
    }
    // `@property` 的 `initial-value` 必须计算独立，`light-dark()` 与系统色固定在默认 `Light` 方案下求值，
    // 直接复用 `effective_system_colors` 与 `resolve_custom::validate_typed_initial` 保持一致，避免误判显式深色调色板。
    let initial_palette =
        super::resolve_reset::effective_system_colors(eval_ctx.env, ColorSchemePref::Light);
    let initial_color_ctx = ColorEvalCtx {
        system_colors: initial_palette,
        used_color_scheme: ColorSchemePref::Light,
        ..*eval_ctx.color_ctx
    };
    let full_cascade = matches!(
        eval_ctx.env.capability.profile(),
        super::capability::CapabilityProfile::FullCascade
    );
    validate_syntax_value(
        &reg.syntax,
        iv,
        eval_ctx.calc,
        &initial_color_ctx,
        full_cascade,
    )
}

fn lookup_container_prop<'a>(
    id: Option<CustomPropId>,
    reg: Option<&RegisteredProperty>,
    ctx: &'a StyleContainerContext<'a>,
    eval_ctx: &ContainerEvalCtx<'_>,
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
    reg.and_then(|r| registered_initial_computed(r, eval_ctx).map(Cow::Owned))
}

fn lookup_parent_prop<'a>(
    id: Option<CustomPropId>,
    reg: Option<&RegisteredProperty>,
    ctx: &'a StyleContainerContext<'a>,
    eval_ctx: &ContainerEvalCtx<'_>,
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
    reg.and_then(|r| registered_initial_computed(r, eval_ctx).map(Cow::Owned))
}

/// 容器作用域 `var()` / `attr()` 替换结果：严格区分合法值、guaranteed-invalid、
/// `attr()` 环冒泡与预算耗尽（避免 DoS 截断被误判为 guaranteed-invalid 从而误匹配未设置属性）。
enum StyleSubstOutcome {
    Value(String),
    GuaranteedInvalid,
    Cycle(String),
    BudgetExceeded,
}

#[allow(clippy::too_many_arguments)]
fn eval_container_attr(
    src: &str,
    inner: &[SpannedToken],
    ctx: &StyleContainerContext<'_>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    eval_ctx: &ContainerEvalCtx<'_>,
    active_attrs: &mut Vec<String>,
    depth: usize,
    remaining_steps: &mut usize,
) -> StyleSubstOutcome {
    let Some((attr_name, kind, fallback_meta)) = parse_attr_header(src, inner) else {
        return StyleSubstOutcome::GuaranteedInvalid;
    };
    let fallback_raw = fallback_meta.map(|fb| fb.text);
    if let Some(fb) = fallback_raw
        && let Err(err) = validate_declaration_value_str(fb, false, true)
    {
        return if err.message().contains("maximum depth") {
            StyleSubstOutcome::BudgetExceeded
        } else {
            StyleSubstOutcome::GuaranteedInvalid
        };
    }
    let parsed_type_syntax = if let AttrKind::TypeSyntax(syntax_tokens) = kind {
        let Some(ps) = parse_allowed_attr_syntax(syntax_tokens) else {
            return StyleSubstOutcome::GuaranteedInvalid;
        };
        Some(ps)
    } else {
        None
    };
    // 与 `resolve_attr.rs` 及 Chrome 158 保持一致：HTML 属性查询按 ASCII 大小写不敏感，
    // 但 `attr()` 环检测覆盖全部类型并在回退求值期间维持当前属性名在栈上，按原始 `attr_name` 精确比对。
    if active_attrs.iter().any(|a| a == attr_name) {
        return StyleSubstOutcome::Cycle(attr_name.to_owned());
    }
    let eval_fallback =
        |fb: Option<&str>, active: &mut Vec<String>, steps: &mut usize| -> StyleSubstOutcome {
            match fb {
                Some("") => StyleSubstOutcome::Value(String::new()),
                Some(raw_fb) => {
                    active.push(attr_name.to_owned());
                    let res = substitute_container_vars_and_attrs(
                        raw_fb,
                        ctx,
                        prop_defs,
                        eval_ctx,
                        active,
                        depth + 1,
                        steps,
                    );
                    active.pop();
                    match res {
                        StyleSubstOutcome::Value(s) => {
                            StyleSubstOutcome::Value(trim_end_css_ws(&s).to_owned())
                        }
                        StyleSubstOutcome::Cycle(entry) => {
                            if entry == attr_name {
                                StyleSubstOutcome::GuaranteedInvalid
                            } else {
                                StyleSubstOutcome::Cycle(entry)
                            }
                        }
                        other => other,
                    }
                }
                None => StyleSubstOutcome::GuaranteedInvalid,
            }
        };
    let present = ctx.attr(attr_name);
    match kind {
        AttrKind::Legacy => {
            if let Some(attr_val) = present.as_deref() {
                return match try_escape_css_string_literal_bounded(attr_val, MAX_VAR_EXPANDED_BYTES)
                {
                    Some(escaped) => StyleSubstOutcome::Value(escaped),
                    None => StyleSubstOutcome::BudgetExceeded,
                };
            }
            if fallback_raw.is_some() {
                eval_fallback(fallback_raw, active_attrs, remaining_steps)
            } else {
                StyleSubstOutcome::Value("\"\"".to_owned())
            }
        }
        AttrKind::RawString => {
            if let Some(attr_val) = present.as_deref() {
                return match try_escape_css_string_literal_bounded(attr_val, MAX_VAR_EXPANDED_BYTES)
                {
                    Some(escaped) => StyleSubstOutcome::Value(escaped),
                    None => StyleSubstOutcome::BudgetExceeded,
                };
            }
            eval_fallback(fallback_raw, active_attrs, remaining_steps)
        }
        AttrKind::Number => {
            if let Some(attr_val) = present.as_deref()
                && let Some(converted) = eval_attr_number_value(attr_val)
            {
                return StyleSubstOutcome::Value(converted);
            }
            eval_fallback(fallback_raw, active_attrs, remaining_steps)
        }
        AttrKind::Unit(unit) => {
            if let Some(attr_val) = present.as_deref()
                && let Some(converted) = eval_attr_unit_value(attr_val, unit)
            {
                return StyleSubstOutcome::Value(converted);
            }
            eval_fallback(fallback_raw, active_attrs, remaining_steps)
        }
        AttrKind::TypeSyntax(_) => {
            let parsed_syntax = parsed_type_syntax.flatten();
            let Some(attr_val) = present.as_deref() else {
                return eval_fallback(fallback_raw, active_attrs, remaining_steps);
            };
            let prepared = match prepare_attr_type_syntax_input(attr_val) {
                AttrPrepareOutcome::Valid(s) => s,
                AttrPrepareOutcome::Invalid => {
                    return eval_fallback(fallback_raw, active_attrs, remaining_steps);
                }
                AttrPrepareOutcome::BudgetExceeded => return StyleSubstOutcome::BudgetExceeded,
            };
            let sub_text = if has_real_var_or_attr_token(&prepared) {
                active_attrs.push(attr_name.to_owned());
                let res = substitute_container_vars_and_attrs(
                    &prepared,
                    ctx,
                    prop_defs,
                    eval_ctx,
                    active_attrs,
                    depth + 1,
                    remaining_steps,
                );
                active_attrs.pop();
                match res {
                    StyleSubstOutcome::Value(text) => text,
                    StyleSubstOutcome::GuaranteedInvalid => {
                        return eval_fallback(fallback_raw, active_attrs, remaining_steps);
                    }
                    StyleSubstOutcome::Cycle(entry) => {
                        if entry == attr_name {
                            return eval_fallback(fallback_raw, active_attrs, remaining_steps);
                        }
                        return StyleSubstOutcome::Cycle(entry);
                    }
                    StyleSubstOutcome::BudgetExceeded => return StyleSubstOutcome::BudgetExceeded,
                }
            } else {
                prepared
            };
            let full_cascade = matches!(
                eval_ctx.env.capability.profile(),
                super::capability::CapabilityProfile::FullCascade
            );
            match finish_attr_type_syntax(&sub_text, parsed_syntax.as_ref(), full_cascade) {
                Some(converted) => StyleSubstOutcome::Value(converted),
                None => eval_fallback(fallback_raw, active_attrs, remaining_steps),
            }
        }
        AttrKind::UnknownUnit => eval_fallback(fallback_raw, active_attrs, remaining_steps),
    }
}

#[allow(clippy::too_many_arguments)]
fn substitute_container_vars_and_attrs(
    input: &str,
    ctx: &StyleContainerContext<'_>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    eval_ctx: &ContainerEvalCtx<'_>,
    active_attrs: &mut Vec<String>,
    depth: usize,
    remaining_steps: &mut usize,
) -> StyleSubstOutcome {
    if depth > MAX_VAR_DEPTH || input.len() > MAX_VAR_EXPANDED_BYTES {
        return StyleSubstOutcome::BudgetExceeded;
    }
    if !has_real_var_or_attr_token(input) {
        return StyleSubstOutcome::Value(input.to_owned());
    }
    let Ok(tokens) = tokenize(input) else {
        return StyleSubstOutcome::GuaranteedInvalid;
    };
    let mut writer = TokenSafeWriter::with_capacity(input.len());
    let mut prev_end = tokens.first().map_or(0, |t| t.span.offset);
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            if *remaining_steps == 0 {
                return StyleSubstOutcome::BudgetExceeded;
            }
            *remaining_steps -= 1;
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return StyleSubstOutcome::GuaranteedInvalid;
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fallback_raw)) = split_var_args(input, inner) else {
                return StyleSubstOutcome::GuaranteedInvalid;
            };
            let cid = CustomPropId::lookup_existing(&var_name);
            let reg = cid.and_then(|id| prop_defs.get(&id));
            if let Some(val) = lookup_container_prop(cid, reg, ctx, eval_ctx) {
                writer.push_substituted(&val);
            } else if let Some(fb) = fallback_raw {
                match substitute_container_vars_and_attrs(
                    fb,
                    ctx,
                    prop_defs,
                    eval_ctx,
                    active_attrs,
                    depth + 1,
                    remaining_steps,
                ) {
                    StyleSubstOutcome::Value(expanded_fb) => writer.push_substituted(&expanded_fb),
                    other => return other,
                }
            } else {
                return StyleSubstOutcome::GuaranteedInvalid;
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return StyleSubstOutcome::BudgetExceeded;
            }
            prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            if *remaining_steps == 0 {
                return StyleSubstOutcome::BudgetExceeded;
            }
            *remaining_steps -= 1;
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return StyleSubstOutcome::GuaranteedInvalid;
            };
            let inner = &tokens[i + 1..close_idx];
            match eval_container_attr(
                input,
                inner,
                ctx,
                prop_defs,
                eval_ctx,
                active_attrs,
                depth,
                remaining_steps,
            ) {
                StyleSubstOutcome::Value(expanded) => writer.push_substituted(&expanded),
                other => return other,
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return StyleSubstOutcome::BudgetExceeded;
            }
            prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
            i = close_idx + 1;
            continue;
        }
        let gap = &input[prev_end..tok.span.offset];
        let tok_end = tok.span.offset + tok.span.len;
        writer.push_literal_with_gap(&tok.token, gap, &input[tok.span.offset..tok_end]);
        prev_end = tok_end;
        if writer.len() > MAX_VAR_EXPANDED_BYTES {
            return StyleSubstOutcome::BudgetExceeded;
        }
        i += 1;
    }
    StyleSubstOutcome::Value(writer.into_string())
}

fn opt_trimmed_eq(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(lhs), Some(rhs)) => {
            zenui_css_value_parse::lexer::trim_css_ascii_ws(lhs)
                == zenui_css_value_parse::lexer::trim_css_ascii_ws(rhs)
        }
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
    let eval_ctx = ContainerEvalCtx {
        calc: &calc,
        color_ctx: &color_ctx,
        env,
    };
    let cur = lookup_container_prop(cid, reg, ctx, &eval_ctx);

    let Some(rhs_raw) = value.as_deref() else {
        // W3C CSS Conditional 5 布尔样式查询 `style(--x)`：当容器上的计算值与该属性的初始值不同时为真。
        // 已注册带初始值属性（含 `syntax: "*"`）遵循规范：等于初始值返回 `False`、覆写为其他值返回 `True`；
        // 未注册或无初始值的通用属性，任意合法非 guaranteed-invalid 值（含空值 `--empty: ;`）均为真。
        if let Some(r) = reg {
            let init = registered_initial_computed(r, &eval_ctx);
            if r.syntax == PropertySyntax::Universal && init.is_none() {
                return TriBool::from_bool(cur.is_some());
            }
            return TriBool::from_bool(!opt_trimmed_eq(cur.as_deref(), init.as_deref()));
        }
        return TriBool::from_bool(cur.is_some());
    };

    if rhs_raw.len() > MAX_VAR_EXPANDED_BYTES {
        return TriBool::False;
    }
    if let Some(kw) = parse_single_wide_keyword(rhs_raw) {
        let target: Option<Cow<'_, str>> = match kw {
            // `revert` / `revert-layer` 无法脱离原点/层上下文求值：按 CSS Conditional 5 与 Chrome 158，
            // 始终求值为 `False`（使 `not style(--x: revert)` 为 `True`），绝不等同于 `initial`。
            CssWideKeyword::Revert | CssWideKeyword::RevertLayer => return TriBool::False,
            CssWideKeyword::Initial => {
                reg.and_then(|r| registered_initial_computed(r, &eval_ctx).map(Cow::Owned))
            }
            CssWideKeyword::Inherit => lookup_parent_prop(cid, reg, ctx, &eval_ctx),
            CssWideKeyword::Unset => {
                let is_inherited = reg.is_none_or(|r| r.inherits);
                if is_inherited {
                    lookup_parent_prop(cid, reg, ctx, &eval_ctx)
                } else {
                    reg.and_then(|r| registered_initial_computed(r, &eval_ctx).map(Cow::Owned))
                }
            }
        };
        return TriBool::from_bool(opt_trimmed_eq(cur.as_deref(), target.as_deref()));
    }

    let mut remaining_steps = MAX_SUBST_STEPS;
    let mut active_attrs = Vec::new();
    let substituted = match substitute_container_vars_and_attrs(
        rhs_raw,
        ctx,
        prop_defs,
        &eval_ctx,
        &mut active_attrs,
        0,
        &mut remaining_steps,
    ) {
        StyleSubstOutcome::Value(text) => text,
        // guaranteed-invalid 右值（如未定义 `var(--missing)` 或无回退失败的 `attr()`）
        // 当且仅当容器当前属性同样为 guaranteed-invalid（`cur.is_none()`）时匹配。
        StyleSubstOutcome::GuaranteedInvalid => return TriBool::from_bool(cur.is_none()),
        StyleSubstOutcome::BudgetExceeded | StyleSubstOutcome::Cycle(_) => return TriBool::False,
    };

    if let Some(r) = reg
        && r.syntax != PropertySyntax::Universal
    {
        let full_cascade = matches!(
            eval_ctx.env.capability.profile(),
            super::capability::CapabilityProfile::FullCascade
        );
        let Some(computed_rhs) =
            validate_syntax_value(&r.syntax, &substituted, &calc, &color_ctx, full_cascade)
        else {
            return TriBool::False;
        };
        return TriBool::from_bool(opt_trimmed_eq(cur.as_deref(), Some(&computed_rhs)));
    }

    TriBool::from_bool(opt_trimmed_eq(cur.as_deref(), Some(&substituted)))
}

//! 自定义属性（`--*`）求值、DFS 循环检测、`var()`/`attr()` 代换与 `direction` 优先求值。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css::parser::parse_inline_style;
use zenui_css::value::{CssValue, CssWideKeyword};

use super::calc_eval::{CalcContext, EvalQty, eval_css_qty, format_css_number, format_css_px};
use super::color_eval::{ColorEvalCtx, EvaluatedColor, eval_css_color};
use super::computed::{ComputedStyle, CustomPropValue, CustomProps, Inherited, RegisteredProps};
use super::facts::{Environment, Facts, ResolveError};
use super::property::{CustomPropId, PropertyId};
use super::resolve::{
    MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, PropertyTrace, RawCandidate, select_winner_index,
};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::shorthand::serialize_css_value_raw;
use super::types::CascadeDirection;
use super::value::{Value, css_value_contains_var};

#[derive(Clone, Debug)]
enum ResolveSlotState {
    Visiting,
    Done(CustomPropValue),
}

pub(crate) struct CustomResolver<'a> {
    prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
    raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
    facts: &'a Facts,
    inherited: &'a Inherited,
    parent_style: Option<&'a ComputedStyle>,
    env: &'a Environment,
    states: BTreeMap<CustomPropId, ResolveSlotState>,
    winners: BTreeMap<CustomPropId, (Option<String>, Vec<String>, bool)>,
    pending_em: Vec<(CustomPropId, String)>,
}

impl<'a> CustomResolver<'a> {
    pub(crate) fn new(
        prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
        raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
        facts: &'a Facts,
        inherited: &'a Inherited,
        parent_style: Option<&'a ComputedStyle>,
        env: &'a Environment,
    ) -> Self {
        Self {
            prop_defs,
            raw_custom,
            facts,
            inherited,
            parent_style,
            env,
            states: BTreeMap::new(),
            winners: BTreeMap::new(),
            pending_em: Vec::new(),
        }
    }

    pub(crate) fn resolve_all(&mut self) -> Result<(), ResolveError> {
        let mut all_ids: BTreeSet<CustomPropId> = BTreeSet::new();
        all_ids.extend(self.raw_custom.keys().copied());
        all_ids.extend(self.prop_defs.keys().copied());
        if let Some(ref inherited_props) = self.inherited.custom_props {
            all_ids.extend(inherited_props.values.keys().copied());
        }
        for (id, _) in self.env.theme_vars.iter() {
            all_ids.insert(id);
        }
        for id in all_ids {
            let _ = self.resolve_one(id, 0)?;
        }
        Ok(())
    }

    fn resolve_one(
        &mut self,
        id: CustomPropId,
        depth: usize,
    ) -> Result<CustomPropValue, ResolveError> {
        if depth > MAX_VAR_DEPTH {
            return Err(ResolveError::EvalDepthExceeded {
                property: id.as_str().to_owned(),
            });
        }
        if let Some(state) = self.states.get(&id) {
            return Ok(match state {
                ResolveSlotState::Visiting => CustomPropValue::GuaranteedInvalid,
                ResolveSlotState::Done(val) => val.clone(),
            });
        }
        self.states.insert(id, ResolveSlotState::Visiting);

        let def = self.prop_defs.get(&id).cloned();
        let cands = self.raw_custom.get(&id);
        let win_idx = cands.and_then(|list| {
            select_winner_index(
                list,
                |c| c.key,
                |c| c.origin,
                |c| match c.decl.value {
                    Value::Wide(kw) => Some(kw.to_css()),
                    _ => None,
                },
            )
        });

        let mut iacvt = false;
        let result = if let (Some(list), Some(idx)) = (cands, win_idx) {
            let winner = &list[idx];
            match winner.decl.value {
                Value::Wide(kw) => match kw.to_css() {
                    CssWideKeyword::Initial => self.initial_for(def.as_ref()),
                    CssWideKeyword::Inherit => self.inherit_for(id, def.as_ref(), true),
                    CssWideKeyword::Unset => self.unset_for(id, def.as_ref()),
                    CssWideKeyword::Revert | CssWideKeyword::RevertLayer => {
                        self.unset_for(id, def.as_ref())
                    }
                },
                Value::Empty => {
                    // `--x:;` 是合法空自定义属性，不同于 guaranteed-invalid。
                    let val = CustomPropValue::Valid(String::new());
                    if let Some(ref d) = def
                        && d.syntax != PropertySyntax::Universal
                    {
                        iacvt = true;
                        self.unset_for(id, Some(d))
                    } else {
                        val
                    }
                }
                _ => {
                    let raw = winner
                        .decl
                        .value
                        .author_custom_text()
                        .or_else(|| winner.decl.value.raw_var_text())
                        .unwrap_or_else(|| {
                            serialize_css_value_raw(&winner.decl.value.to_css_value())
                        });
                    match self.substitute_vars_text(&raw, depth + 1, false)? {
                        Some(substituted) => {
                            if let Some(ref d) = def
                                && d.syntax != PropertySyntax::Universal
                            {
                                if contains_em_unit(&substituted)
                                    && matches!(
                                        d.syntax,
                                        PropertySyntax::Length | PropertySyntax::LengthPercentage
                                    )
                                {
                                    self.pending_em.push((id, substituted.clone()));
                                    CustomPropValue::Valid(substituted)
                                } else if let Some(typed) =
                                    self.validate_typed_custom(&d.syntax, &substituted)
                                {
                                    CustomPropValue::Valid(typed)
                                } else {
                                    iacvt = true;
                                    self.unset_for(id, Some(d))
                                }
                            } else {
                                CustomPropValue::Valid(substituted)
                            }
                        }
                        None => {
                            iacvt = true;
                            if def.is_some() {
                                self.unset_for(id, def.as_ref())
                            } else {
                                CustomPropValue::GuaranteedInvalid
                            }
                        }
                    }
                }
            }
        } else {
            self.unset_for(id, def.as_ref())
        };

        if let Some(list) = cands {
            let winner_lbl = win_idx.and_then(|i| list[i].label.clone());
            let mut matched: Vec<String> = list.iter().filter_map(|c| c.label.clone()).collect();
            matched.sort();
            matched.dedup();
            self.winners.insert(id, (winner_lbl, matched, iacvt));
        }

        self.states
            .insert(id, ResolveSlotState::Done(result.clone()));
        Ok(result)
    }

    fn initial_for(&self, def: Option<&RegisteredProperty>) -> CustomPropValue {
        match def.and_then(|d| d.initial_value.as_ref()) {
            Some(init) => {
                if let Some(d) = def
                    && d.syntax != PropertySyntax::Universal
                    && let Some(norm) = self.validate_typed_custom(&d.syntax, init)
                {
                    return CustomPropValue::Valid(norm);
                }
                CustomPropValue::Valid(init.clone())
            }
            None => CustomPropValue::GuaranteedInvalid,
        }
    }

    fn inherit_for(
        &self,
        id: CustomPropId,
        def: Option<&RegisteredProperty>,
        explicit_inherit: bool,
    ) -> CustomPropValue {
        if explicit_inherit
            && let Some(parent) = self.parent_style
            && let Some(ref slots) = parent.slots
            && let Some(val) = slots.values.get(&id)
        {
            return val.clone();
        }
        if let Some(ref inherited_props) = self.inherited.custom_props
            && let Some(val) = inherited_props.values.get(&id)
        {
            return val.clone();
        }
        if let Some(theme_raw) = self.env.theme_vars.get(id) {
            return CustomPropValue::Valid(theme_raw.to_owned());
        }
        self.initial_for(def)
    }

    fn unset_for(&self, id: CustomPropId, def: Option<&RegisteredProperty>) -> CustomPropValue {
        if let Some(d) = def
            && !d.inherits
        {
            return self.initial_for(Some(d));
        }
        self.inherit_for(id, def, false)
    }

    fn validate_typed_custom(&self, syntax: &PropertySyntax, raw: &str) -> Option<String> {
        let calc = CalcContext {
            root_font_size_px: self.env.scaled_root_font_size().to_f64_px(),
            elem_font_size_px: self.env.scaled_root_font_size().to_f64_px(),
            viewport_width_px: self.env.viewport_width.to_f64_px(),
            viewport_height_px: self.env.viewport_height.to_f64_px(),
            text_scale: self.env.text_scale.to_f64(),
            scale_absolute_lengths: false,
        };
        let color_ctx = ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(self.inherited.color),
            system_colors: self.env.system_colors,
            calc,
        };
        validate_syntax_value(syntax, raw, &calc, &color_ctx)
    }

    pub(crate) fn finalize_em_typed(&mut self, calc: &CalcContext, color_ctx: &ColorEvalCtx) {
        let pending = std::mem::take(&mut self.pending_em);
        for (id, raw) in pending {
            if let Some(def) = self.prop_defs.get(&id) {
                let next = match validate_syntax_value(&def.syntax, &raw, calc, color_ctx) {
                    Some(norm) => CustomPropValue::Valid(norm),
                    None => self.unset_for(id, Some(def)),
                };
                self.states.insert(id, ResolveSlotState::Done(next));
            }
        }
    }

    /// 记号级 `var(--name[, fallback])` 与 CSS Values 5 `attr(<name>)` 展开；若无法代换返回 `Ok(None)`（或严格模式报错）。
    fn substitute_vars_text(
        &mut self,
        input: &str,
        depth: usize,
        strict_missing: bool,
    ) -> Result<Option<String>, ResolveError> {
        if depth > MAX_VAR_DEPTH {
            return Err(ResolveError::EvalDepthExceeded {
                property: input.chars().take(64).collect(),
            });
        }
        let lower = input.to_ascii_lowercase();
        if !lower.contains("var(") && !lower.contains("attr(") {
            return Ok(Some(input.to_owned()));
        }
        let Ok(tokens) = tokenize(input) else {
            return Ok(None);
        };
        let mut out = String::with_capacity(input.len());
        let ok = self.expand_token_slice(input, &tokens, depth, strict_missing, &mut out)?;
        if !ok {
            return Ok(None);
        }
        Ok(Some(out))
    }

    fn expand_token_slice(
        &mut self,
        src: &str,
        tokens: &[SpannedToken],
        depth: usize,
        strict_missing: bool,
        out: &mut String,
    ) -> Result<bool, ResolveError> {
        let mut i = 0;
        while i < tokens.len() {
            let tok = &tokens[i];
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("attr")
            {
                let Some(close_idx) = find_matching_paren(tokens, i) else {
                    return Ok(false);
                };
                let inner = &tokens[i + 1..close_idx];
                let attr_ident = inner.iter().find_map(|t| match &t.token {
                    CssToken::Whitespace => None,
                    CssToken::Ident(id) => Some(id.as_str()),
                    _ => None,
                });
                if let Some(attr_name) = attr_ident {
                    let attr_val = self
                        .facts
                        .subject()
                        .and_then(|n| n.attr(attr_name))
                        .unwrap_or("");
                    let escaped = attr_val.replace('\\', "\\\\").replace('"', "\\\"");
                    out.push('"');
                    out.push_str(&escaped);
                    out.push('"');
                    i = close_idx + 1;
                    continue;
                }
            }
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("var")
            {
                let Some(close_idx) = find_matching_paren(tokens, i) else {
                    return Ok(false);
                };
                let inner = &tokens[i + 1..close_idx];
                let Some((var_name, fallback_slice)) = split_var_args(src, inner) else {
                    return Ok(false);
                };
                let lookup_val =
                    if let Ok(PropertyId::Custom(cid)) = PropertyId::try_from_css_name(&var_name) {
                        let val = self.resolve_one(cid, depth + 1)?;
                        if let CustomPropValue::Valid(s) = val {
                            Some(s)
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                let replacement = if let Some(valid) = lookup_val {
                    valid
                } else if let Some(fb_raw) = fallback_slice {
                    match self.substitute_vars_text(fb_raw, depth + 1, strict_missing)? {
                        Some(expanded_fb) => expanded_fb,
                        None => return Ok(false),
                    }
                } else {
                    if strict_missing && !self.is_registered_name(&var_name) {
                        return Err(ResolveError::MissingThemeToken { name: var_name });
                    }
                    return Ok(false);
                };

                if out.len().saturating_add(replacement.len()) > MAX_VAR_EXPANDED_BYTES {
                    return Err(ResolveError::EvalDepthExceeded { property: var_name });
                }
                // 保持记号邻接安全：在非空白相邻记号之间避免意外黏连
                out.push_str(&replacement);
                i = close_idx + 1;
                continue;
            }
            let slice = &src[tok.span.offset..tok.span.offset + tok.span.len];
            out.push_str(slice);
            i += 1;
        }
        Ok(true)
    }

    pub(crate) fn is_registered_name(&self, name: &str) -> bool {
        PropertyId::try_from_css_name(name)
            .ok()
            .and_then(|p| match p {
                PropertyId::Custom(id) => Some(self.prop_defs.contains_key(&id)),
                _ => None,
            })
            .unwrap_or(false)
    }

    pub(crate) fn value_of(&self, id: CustomPropId) -> CustomPropValue {
        match self.states.get(&id) {
            Some(ResolveSlotState::Done(v)) => v.clone(),
            _ => CustomPropValue::GuaranteedInvalid,
        }
    }

    pub(crate) fn commit_into_style(
        &self,
        style: &mut ComputedStyle,
        traces: &mut BTreeMap<String, PropertyTrace>,
        record_trace: bool,
    ) {
        let mut reg_map = BTreeMap::new();
        let mut inherited_reg_map = BTreeMap::new();
        let mut custom_map = BTreeMap::new();
        for (&id, state) in &self.states {
            let ResolveSlotState::Done(val) = state else {
                continue;
            };
            if let Some(def) = self.prop_defs.get(&id) {
                reg_map.insert(id, val.clone());
                if def.inherits {
                    inherited_reg_map.insert(id, val.clone());
                }
            } else {
                custom_map.insert(id, val.clone());
            }
            if record_trace && let Some((winner, matched, iacvt)) = self.winners.get(&id) {
                traces.insert(
                    id.as_str().to_owned(),
                    PropertyTrace {
                        value: val.as_valid().unwrap_or("").trim().to_owned(),
                        winner: winner.clone(),
                        matched: matched.clone(),
                        invalid_at_computed_value_time: *iacvt,
                    },
                );
            }
        }
        if !reg_map.is_empty() {
            style.slots = Some(Arc::new(RegisteredProps { values: reg_map }));
        }
        if !inherited_reg_map.is_empty() {
            style.inherited_registered = Some(Arc::new(inherited_reg_map));
        }
        if !custom_map.is_empty() {
            style.custom = Some(Arc::new(CustomProps { values: custom_map }));
        }
    }
}

fn find_matching_paren(tokens: &[SpannedToken], func_idx: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = func_idx + 1;
    while i < tokens.len() {
        match tokens[i].token {
            CssToken::Function(_) | CssToken::LeftParen => depth += 1,
            CssToken::RightParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_var_args<'a>(src: &'a str, inner: &[SpannedToken]) -> Option<(String, Option<&'a str>)> {
    let mut i = 0;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    let CssToken::Ident(name) = &inner.get(i)?.token else {
        return None;
    };
    if !PropertyId::is_valid_custom_name(name) {
        return None;
    }
    i += 1;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    if i >= inner.len() {
        return Some((name.clone(), None));
    }
    if !matches!(inner[i].token, CssToken::Comma) {
        return None;
    }
    let after_comma = inner[i].span.offset + inner[i].span.len;
    let end = inner
        .last()
        .map(|t| t.span.offset + t.span.len)
        .unwrap_or(after_comma);
    Some((name.clone(), Some(&src[after_comma..end])))
}

fn contains_em_unit(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i].eq_ignore_ascii_case(&b'e')
            && bytes[i + 1].eq_ignore_ascii_case(&b'm')
            && i > 0
            && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.')
            && (i + 2 == bytes.len() || !bytes[i + 2].is_ascii_alphanumeric())
        {
            return true;
        }
    }
    false
}

fn validate_syntax_value(
    syntax: &PropertySyntax,
    raw: &str,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if *syntax == PropertySyntax::Universal {
        return Some(raw.to_owned());
    }
    let decl_text = format!("--p: {raw}");
    let parsed = parse_inline_style(&decl_text).ok()?;
    let [decl] = parsed.as_slice() else {
        return None;
    };
    match syntax {
        PropertySyntax::Length => {
            let px = eval_css_qty(&decl.value, calc)?.to_px()?;
            Some(format_css_px(px))
        }
        PropertySyntax::Percentage => match eval_css_qty(&decl.value, calc)? {
            EvalQty::Percent(p) => Some(format!("{}%", format_css_number(p))),
            _ => None,
        },
        PropertySyntax::LengthPercentage => match eval_css_qty(&decl.value, calc)? {
            EvalQty::Px(px) => Some(format_css_px(px)),
            EvalQty::Number(0.0) => Some("0px".to_owned()),
            EvalQty::Percent(p) => Some(format!("{}%", format_css_number(p))),
            EvalQty::PxPercent { .. } => Some(raw.trim().to_owned()),
            _ => None,
        },
        PropertySyntax::Color => {
            let c = eval_css_color(&decl.value, color_ctx)?;
            Some(c.to_css_string())
        }
        PropertySyntax::Number => {
            let n = eval_css_qty(&decl.value, calc)?.to_number()?;
            Some(format_css_number(n))
        }
        PropertySyntax::Integer => {
            let n = eval_css_qty(&decl.value, calc)?.to_number()?;
            if (n - n.round()).abs() > 1e-6 {
                return None;
            }
            Some((n.round() as i64).to_string())
        }
        PropertySyntax::Angle => {
            let d = eval_css_qty(&decl.value, calc)?.to_deg()?;
            Some(format!("{}deg", format_css_number(d.to_f64_deg())))
        }
        PropertySyntax::Time => {
            let ms = eval_css_qty(&decl.value, calc)?.to_ms()?;
            Some(format!(
                "{}s",
                format_css_number(f64::from(ms.millis()) / 1000.0)
            ))
        }
        PropertySyntax::Ident(expected) => match &decl.value {
            CssValue::Ident(actual) if actual == expected => Some(actual.clone()),
            _ => None,
        },
        PropertySyntax::Union(branches) => branches
            .iter()
            .find_map(|b| validate_syntax_value(b, raw, calc, color_ctx)),
        PropertySyntax::Universal => Some(raw.to_owned()),
        _ => Some(raw.trim().to_owned()),
    }
}

pub(crate) fn resolve_direction(
    cands: &[RawCandidate],
    custom: &CustomResolver<'_>,
    inherited: &Inherited,
    env: &Environment,
) -> Result<CascadeDirection, ResolveError> {
    let Some(idx) = select_winner_index(
        cands,
        |c| c.key,
        |c| c.origin,
        |c| match c.decl.value {
            Value::Wide(kw) => Some(kw.to_css()),
            _ => None,
        },
    ) else {
        return Ok(inherited.direction);
    };
    let winner = &cands[idx];
    let val = winner.decl.value.to_css_value();
    let effective = if css_value_contains_var(&val) {
        let raw = winner
            .decl
            .value
            .raw_var_text()
            .unwrap_or_else(|| serialize_css_value_raw(&val));
        let mut clone_lookup = |name: &str| -> Option<String> {
            let PropertyId::Custom(id) = PropertyId::try_from_css_name(name).ok()? else {
                return None;
            };
            custom.value_of(id).as_valid().map(str::to_owned)
        };
        let Some(sub) = substitute_resolved_vars(&raw, &mut clone_lookup, 0)? else {
            return Ok(inherited.direction);
        };
        let Ok(parsed) = parse_inline_style(&format!("direction: {sub}")) else {
            return Ok(inherited.direction);
        };
        match parsed.into_iter().next() {
            Some(d) => d.value,
            None => return Ok(inherited.direction),
        }
    } else {
        val
    };
    match effective {
        CssValue::Wide(CssWideKeyword::Initial) => Ok(CascadeDirection::Ltr),
        CssValue::Wide(CssWideKeyword::Inherit | CssWideKeyword::Unset) => Ok(inherited.direction),
        CssValue::Ident(s) if s.eq_ignore_ascii_case("rtl") => Ok(CascadeDirection::Rtl),
        CssValue::Ident(s) if s.eq_ignore_ascii_case("ltr") => Ok(CascadeDirection::Ltr),
        _ => {
            let _ = env;
            Ok(inherited.direction)
        }
    }
}

pub(crate) fn substitute_resolved_vars(
    input: &str,
    lookup: &mut impl FnMut(&str) -> Option<String>,
    depth: usize,
) -> Result<Option<String>, ResolveError> {
    if depth > MAX_VAR_DEPTH {
        return Err(ResolveError::EvalDepthExceeded {
            property: input.chars().take(64).collect(),
        });
    }
    if !input.to_ascii_lowercase().contains("var(") {
        return Ok(Some(input.to_owned()));
    }
    let Ok(tokens) = tokenize(input) else {
        return Ok(None);
    };
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(None);
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(input, inner) else {
                return Ok(None);
            };
            let rep = if let Some(val) = lookup(&var_name) {
                val
            } else if let Some(fb_raw) = fb {
                match substitute_resolved_vars(fb_raw, lookup, depth + 1)? {
                    Some(s) => s,
                    None => return Ok(None),
                }
            } else {
                return Ok(None);
            };
            if out.len().saturating_add(rep.len()) > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded { property: var_name });
            }
            out.push_str(&rep);
            i = close_idx + 1;
            continue;
        }
        out.push_str(&input[tok.span.offset..tok.span.offset + tok.span.len]);
        i += 1;
    }
    Ok(Some(out))
}

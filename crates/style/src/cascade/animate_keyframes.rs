//! S06 `@keyframes` 停点预编译与时间线纯函数求值器（遵循 CSS Animations Level 1）。
//!
//! 关键帧在动画启动或元素 `base_style` / 环境变更时预编译一次为 [`CompiledKeyframeTimeline`]，
//! 运行期逐帧采样直接执行纯定点/Oklab 插值，全程零 CSS 词法与语法重解析。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css_ir::value::{CssValue, CssWideKeyword};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::lexer::{CssToken, tokenize};

use super::animate::{
    AnimCategoryFlags, AnimatableProp, anim_category, calc_context_for_style, copy_property_value,
    interpolate_property_into, resync_animated_border_widths, resync_animated_current_color,
};
use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, CustomPropValue, Inherited, RegisteredProps};
#[cfg(not(feature = "runtime-css"))]
use super::decl_validate::is_valid_physical_longhand;
use super::facts::{Environment, Facts};
use super::motion_ir::{
    AnimationDirectionVal, AnimationFillModeVal, AnimationIterationCountVal, AnimationPlayStateVal,
    EasingFunction, ResolvedAnimationLayer, eval_easing_function_single,
};
use super::property::{CustomPropId, PropertyId, StandardProperty};
#[cfg(feature = "runtime-css")]
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::resolve_apply::apply_standard_longhand;
use super::resolve_reset::{
    compute_used_color_scheme, effective_system_colors, reset_property_to_initial,
};
#[cfg(feature = "runtime-css")]
use super::resolve_var::{
    TokenSafeWriter, find_matching_paren, has_real_var_token, reparse_substituted_value,
    split_var_args,
};
#[cfg(not(feature = "runtime-css"))]
use super::resolve_var_static::StaticCustomResolver;
use super::sheet::KeyframesDef;
#[cfg(feature = "runtime-css")]
use super::shorthand::expand_shorthand_after_var;
#[cfg(not(feature = "runtime-css"))]
use super::shorthand::expand_shorthand_after_var_ast;
use super::shorthand::{ExpandedDecl, expand_to_physical, serialize_css_value_raw};
use super::types::FixedPx;
use super::value::{Decl, css_value_contains_var};
use super::written::WrittenProperties;

/// 预编译后的单个关键帧停点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledKeyframeStop {
    /// 归一化停点偏移（万分之一百分点 `0..=1_000_000`，`1_000_000` 对应 `100%`）。
    pub offset_bp: u32,
    /// 在该停点处求值完成的目标计算样式（未显式声明 `border-*-style` 的停点保留未归零的
    /// `border-*-width` 中间值，由合成后的 `resync_animated_border_widths` 统一落盘最终计算值）。
    pub style: ComputedStyle,
    /// 该停点显式写入的标准物理属性掩码。
    pub written: WrittenProperties,
    /// 该停点显式写入的已注册自定义属性句柄集合。
    pub written_custom: Vec<CustomPropId>,
    /// 本停点声明的 `animation-timing-function` 段级缓动覆写（CSS Animations 1）。
    pub timing_override: Option<EasingFunction>,
}

impl CompiledKeyframeStop {
    /// 返回归一化浮点偏移（`0.0..=1.0`）。
    #[must_use]
    pub fn offset(&self) -> f64 {
        f64::from(self.offset_bp) / 1_000_000.0
    }
}

/// 面向具体元素 `base_style` 与 `Environment` 预编译后的 `@keyframes` 时间线。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledKeyframeTimeline {
    /// 关键帧名称。
    pub name: String,
    /// 按 `offset_bp` 严格升序排列的合并停点列表。
    pub stops: Vec<CompiledKeyframeStop>,
    /// 所有停点并集涉及的标准物理属性掩码（已剔除 `animation-*`/`transition-*`）。
    pub animated_standard: WrittenProperties,
    /// 所有停点并集涉及的已注册自定义属性列表（有序去重）。
    pub animated_custom: Vec<CustomPropId>,
    /// 预计算的动画影响类别并集（用于渲染器 O(1) 判断是否涉及布局或文本重排）。
    pub categories: AnimCategoryFlags,
    /// 本时间线停点预编译期间实际读取的视口轴（无视口单位时缩放期间无需重编时间线）。
    pub viewport_used: super::viewport_deps::ViewportUseFlags,
}

/// 单次关键帧时间线采样结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyframeEvalResult {
    /// 动画在当前时钟点是否仍需继续推进（未结束且未暂停）。
    pub active: bool,
    /// 本次采样是否向 `dst` 写入了关键帧样式（如处于延迟前且无 `backwards` 填充时为 `false`）。
    pub applied: bool,
    /// 有限次动画是否已抵达或越过活动终点。
    pub finished: bool,
    /// 本次写入触及的动画属性类别。
    pub affected_categories: AnimCategoryFlags,
    /// 本次写入覆盖的标准物理属性掩码。
    pub written: WrittenProperties,
}

const fn is_non_animatable_keyframe_prop(prop: StandardProperty) -> bool {
    matches!(
        prop,
        StandardProperty::Animation
            | StandardProperty::AnimationName
            | StandardProperty::AnimationDuration
            | StandardProperty::AnimationTimingFunction
            | StandardProperty::AnimationDelay
            | StandardProperty::AnimationIterationCount
            | StandardProperty::AnimationDirection
            | StandardProperty::AnimationFillMode
            | StandardProperty::AnimationPlayState
            | StandardProperty::AnimationTimeline
            | StandardProperty::AnimationRange
            | StandardProperty::AnimationRangeStart
            | StandardProperty::AnimationRangeEnd
            | StandardProperty::Transition
            | StandardProperty::TransitionProperty
            | StandardProperty::TransitionBehavior
            | StandardProperty::TransitionDelay
            | StandardProperty::TransitionDuration
            | StandardProperty::TransitionTimingFunction
            | StandardProperty::Direction
            | StandardProperty::WillChange
            | StandardProperty::Contain
            | StandardProperty::All
    )
}

#[cfg(feature = "runtime-css")]
fn lookup_custom_var<'a>(
    name: &str,
    base_style: &'a ComputedStyle,
    env: &'a Environment,
) -> Option<&'a str> {
    let id = CustomPropId::lookup_existing(name)?;
    if let Some(val) = base_style.slots.as_deref().and_then(|s| s.values.get(&id)) {
        return val.as_valid();
    }
    if let Some(val) = base_style.custom.as_deref().and_then(|c| c.values.get(&id)) {
        return val.as_valid();
    }
    env.theme_vars.reduced_get(id)
}

#[cfg(feature = "runtime-css")]
fn substitute_keyframe_vars_inner(
    input: &str,
    base_style: &ComputedStyle,
    env: &Environment,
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
    let mut prev_end = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        if *remaining_steps == 0 {
            return None;
        }
        let tok = &tokens[i];
        if let CssToken::Function(ref fname) = tok.token
            && fname.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            *remaining_steps = remaining_steps.saturating_sub(1);
            let inner = &tokens[i + 1..close_idx];
            let (var_name, fallback) = split_var_args(input, inner)?;
            let resolved = match lookup_custom_var(&var_name, base_style, env) {
                Some(v) => {
                    substitute_keyframe_vars_inner(v, base_style, env, depth + 1, remaining_steps)?
                }
                None => {
                    let fb = fallback?;
                    substitute_keyframe_vars_inner(fb, base_style, env, depth + 1, remaining_steps)?
                }
            };
            writer.push_substituted(&resolved);
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return None;
            }
            prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
            i = close_idx + 1;
            continue;
        }
        let gap = &input[prev_end..tok.span.offset];
        let slice = &input[tok.span.offset..tok.span.offset + tok.span.len];
        writer.push_literal_with_gap(&tok.token, gap, slice);
        if writer.len() > MAX_VAR_EXPANDED_BYTES {
            return None;
        }
        prev_end = tok.span.offset + tok.span.len;
        i += 1;
    }
    Some(writer.into_string())
}

#[cfg(feature = "runtime-css")]
fn substitute_keyframe_vars(
    input: &str,
    base_style: &ComputedStyle,
    env: &Environment,
) -> Option<String> {
    let mut remaining = MAX_SUBST_STEPS;
    substitute_keyframe_vars_inner(input, base_style, env, 0, &mut remaining)
}

impl CompiledKeyframeTimeline {
    /// 将 [`KeyframesDef`] 按元素当前 `base_style` 与 `env` 预编译为可零解析逐帧求值的时间线。
    #[must_use]
    pub fn compile(kf: &KeyframesDef, base_style: &ComputedStyle, env: &Environment) -> Self {
        let mut grouped: Vec<(u32, Vec<Decl>)> = Vec::new();
        for stop in &kf.stops {
            for &offset_bp in &stop.offsets_bp {
                if offset_bp > 1_000_000 {
                    continue;
                }
                let entry = match grouped.binary_search_by_key(&offset_bp, |&(k, _)| k) {
                    Ok(idx) => &mut grouped[idx].1,
                    Err(idx) => {
                        grouped.insert(idx, (offset_bp, Vec::new()));
                        &mut grouped[idx].1
                    }
                };
                for decl in stop.decls.iter() {
                    // CSS Animations 1 规定 `@keyframes` 内 `!important` 声明被忽略。
                    if !decl.important {
                        entry.push(*decl);
                    }
                }
            }
        }

        let vp_scope = super::viewport_deps::ViewportUseScope::enter();
        let dir = base_style.props.direction;
        let used_scheme =
            compute_used_color_scheme(base_style.props.color_scheme.as_deref(), env.color_scheme);
        let sys_colors = effective_system_colors(env, used_scheme);
        let dummy_facts = Facts::default();
        let dummy_inherited = Inherited::default();

        let mut stops = Vec::with_capacity(grouped.len());
        let mut animated_standard = WrittenProperties::EMPTY;
        let mut animated_custom_set = BTreeSet::new();

        for (offset_bp, decls) in grouped {
            let mut stop_style = base_style.clone();
            let mut written = WrittenProperties::EMPTY;
            let mut written_custom_set = BTreeSet::new();
            let mut timing_override: Option<EasingFunction> = None;

            // 先按声明顺序展开全部标准物理属性与自定义属性（后声明覆盖前声明）。
            type ShorthandCacheEntry = (
                StandardProperty,
                String,
                Option<Vec<(StandardProperty, CssValue)>>,
            );
            let mut resolved_standard: BTreeMap<StandardProperty, CssValue> = BTreeMap::new();
            let mut resolved_custom: BTreeMap<CustomPropId, String> = BTreeMap::new();
            let mut pending_shorthand_cache: Vec<ShorthandCacheEntry> = Vec::new();

            for decl in &decls {
                match decl.property {
                    PropertyId::Standard(prop) => {
                        // `all` 简写若先展开会污染全部物理长手与 `animation-timing-function`，
                        // 须先于简写展开按不可动画属性跳过；`will-change` / `contain` 同理。
                        if matches!(
                            prop,
                            StandardProperty::All
                                | StandardProperty::WillChange
                                | StandardProperty::Contain
                        ) {
                            continue;
                        }
                        let raw_val = decl.value.to_css_value_cow();
                        let expanded = expand_to_physical(
                            prop,
                            &raw_val,
                            decl.value.raw_var_text_ref(),
                            dir,
                            env.capability,
                        );
                        for item in expanded {
                            match item {
                                ExpandedDecl::Direct {
                                    target,
                                    value,
                                    raw_var_text,
                                    has_var_or_attr,
                                    ..
                                } => {
                                    #[cfg(feature = "runtime-css")]
                                    let effective = if has_var_or_attr
                                        && css_value_contains_var(value.as_ref())
                                    {
                                        let raw_owned;
                                        let raw = match raw_var_text.as_deref() {
                                            Some(r) => r,
                                            None => {
                                                raw_owned = serialize_css_value_raw(value.as_ref());
                                                raw_owned.as_str()
                                            }
                                        };
                                        let Some(sub) =
                                            substitute_keyframe_vars(raw, base_style, env)
                                        else {
                                            continue;
                                        };
                                        let Some(reparsed) =
                                            reparse_substituted_value(target.css_name(), &sub)
                                        else {
                                            continue;
                                        };
                                        if env
                                            .capability
                                            .check_substituted_property_value(
                                                target, &reparsed, &sub,
                                            )
                                            .is_err()
                                        {
                                            continue;
                                        }
                                        reparsed
                                    } else {
                                        value.into_owned()
                                    };
                                    #[cfg(not(feature = "runtime-css"))]
                                    let effective = {
                                        let _ = raw_var_text;
                                        if has_var_or_attr && css_value_contains_var(value.as_ref())
                                        {
                                            let Some((sub, sub_raw)) =
                                                StaticCustomResolver::substitute_keyframe_ast(
                                                    value.as_ref(),
                                                    base_style,
                                                    env,
                                                )
                                            else {
                                                continue;
                                            };
                                            let raw_owned;
                                            let raw_check = match sub_raw.as_deref() {
                                                Some(r) => r,
                                                None => {
                                                    raw_owned = serialize_css_value_raw(&sub);
                                                    raw_owned.as_str()
                                                }
                                            };
                                            if env
                                                .capability
                                                .check_substituted_property_value(
                                                    target, &sub, raw_check,
                                                )
                                                .is_err()
                                            {
                                                continue;
                                            }
                                            if !is_valid_physical_longhand(
                                                target,
                                                &sub,
                                                Some(raw_check),
                                            ) {
                                                continue;
                                            }
                                            sub
                                        } else {
                                            value.into_owned()
                                        }
                                    };
                                    resolved_standard.insert(target, effective);
                                }
                                ExpandedDecl::PendingShorthand {
                                    target,
                                    shorthand,
                                    raw_text,
                                    #[cfg(any(not(feature = "runtime-css"), test))]
                                    value,
                                } => {
                                    let idx =
                                        if let Some(pos) = pending_shorthand_cache.iter().position(
                                            |(sh, raw, _)| *sh == shorthand && *raw == raw_text,
                                        ) {
                                            pos
                                        } else {
                                            #[cfg(feature = "runtime-css")]
                                            let computed = {
                                                #[cfg(test)]
                                                let _ = value;
                                                substitute_keyframe_vars(&raw_text, base_style, env)
                                                    .and_then(|sub| {
                                                        expand_shorthand_after_var(
                                                            shorthand,
                                                            &sub,
                                                            dir,
                                                            env.capability,
                                                        )
                                                    })
                                            };
                                            #[cfg(not(feature = "runtime-css"))]
                                            let computed =
                                                StaticCustomResolver::substitute_keyframe_ast(
                                                    value.as_ref(),
                                                    base_style,
                                                    env,
                                                )
                                                .and_then(|(sub, sub_raw)| {
                                                    expand_shorthand_after_var_ast(
                                                        shorthand,
                                                        sub,
                                                        sub_raw.as_deref(),
                                                        dir,
                                                        env.capability,
                                                    )
                                                });
                                            pending_shorthand_cache
                                                .push((shorthand, raw_text, computed));
                                            pending_shorthand_cache.len() - 1
                                        };
                                    if let Some(list) = &pending_shorthand_cache[idx].2 {
                                        for (t, v) in list {
                                            if *t == target {
                                                resolved_standard.insert(*t, v.clone());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    PropertyId::Custom(cid) => {
                        if base_style
                            .slots
                            .as_deref()
                            .is_some_and(|s| s.values.contains_key(&cid))
                        {
                            #[cfg(feature = "runtime-css")]
                            {
                                let raw_css = decl.value.raw_var_text().unwrap_or_else(|| {
                                    serialize_css_value_raw(&decl.value.to_css_value())
                                });
                                if let Some(sub) =
                                    substitute_keyframe_vars(&raw_css, base_style, env)
                                {
                                    resolved_custom.insert(cid, sub);
                                }
                            }
                            #[cfg(not(feature = "runtime-css"))]
                            {
                                let ast = decl.value.to_css_value_cow();
                                if let Some((sub, sub_raw)) =
                                    StaticCustomResolver::substitute_keyframe_ast(
                                        ast.as_ref(),
                                        base_style,
                                        env,
                                    )
                                {
                                    let txt =
                                        sub_raw.unwrap_or_else(|| serialize_css_value_raw(&sub));
                                    resolved_custom.insert(cid, txt);
                                }
                            }
                        }
                    }
                }
            }

            // 1. 提取停点级 `animation-timing-function`。
            let mut calc_ctx = calc_context_for_style(&stop_style, env);
            if let Some(tf_val) =
                resolved_standard.remove(&StandardProperty::AnimationTimingFunction)
                && let Some(easing) = eval_easing_function_single(&tf_val, &calc_ctx)
            {
                timing_override = Some(easing);
            }

            // 2. 先求值 `font-size`，使同停点内的 `em` 与 `lh` 单位感知更新后的字号。
            let mut exact_colors = BTreeMap::new();
            let mut cc_props = BTreeSet::new();
            let apply_one = |prop: StandardProperty,
                             val: &CssValue,
                             style: &mut ComputedStyle,
                             calc: &CalcContext,
                             color_ctx: &ColorEvalCtx,
                             exact: &mut BTreeMap<StandardProperty, EvaluatedColor>,
                             cc: &mut BTreeSet<StandardProperty>|
             -> bool {
                if let CssValue::Wide(kw) = val {
                    match kw {
                        CssWideKeyword::Initial | CssWideKeyword::Unset => {
                            reset_property_to_initial(
                                prop,
                                style,
                                &dummy_inherited,
                                env,
                                color_ctx.current_color,
                                sys_colors,
                                exact,
                                cc,
                            );
                            return true;
                        }
                        CssWideKeyword::Inherit
                        | CssWideKeyword::Revert
                        | CssWideKeyword::RevertLayer => return true,
                    }
                }
                match apply_standard_longhand(
                    prop,
                    val,
                    style,
                    calc,
                    color_ctx,
                    &dummy_facts,
                    &dummy_inherited,
                    env,
                    false,
                ) {
                    Ok(Some(outcome)) => {
                        if prop != StandardProperty::Color {
                            if let Some(tmpl) = outcome.current_color_template {
                                style.set_current_color_expr(prop, tmpl);
                            } else {
                                style.clear_current_color_expr(prop);
                            }
                        }
                        true
                    }
                    _ => false,
                }
            };

            let mut color_ctx = ColorEvalCtx {
                current_color: EvaluatedColor::from_rgba8(stop_style.text.color),
                system_colors: sys_colors,
                used_color_scheme: used_scheme,
                calc: calc_ctx,
            };

            if let Some(fs_val) = resolved_standard.remove(&StandardProperty::FontSize) {
                let mut fs_calc = calc_ctx;
                fs_calc.scale_absolute_lengths = true;
                fs_calc.percent_basis_px = Some(base_style.text.font_size.to_f64_px());
                if apply_one(
                    StandardProperty::FontSize,
                    &fs_val,
                    &mut stop_style,
                    &fs_calc,
                    &color_ctx,
                    &mut exact_colors,
                    &mut cc_props,
                ) {
                    written.insert(StandardProperty::FontSize);
                    calc_ctx = calc_context_for_style(&stop_style, env);
                    color_ctx.calc = calc_ctx;
                }
            }

            // 3. 再求值 `color`，使同停点内的 `currentColor` 感知本停点更新后的文字色。
            if let Some(c_val) = resolved_standard.remove(&StandardProperty::Color)
                && apply_one(
                    StandardProperty::Color,
                    &c_val,
                    &mut stop_style,
                    &calc_ctx,
                    &color_ctx,
                    &mut exact_colors,
                    &mut cc_props,
                )
            {
                written.insert(StandardProperty::Color);
                color_ctx.current_color = EvaluatedColor::from_rgba8(stop_style.text.color);
            }

            // 4. 求值其余全部可动画物理标准长手。
            for (prop, val) in &resolved_standard {
                if is_non_animatable_keyframe_prop(*prop) {
                    continue;
                }
                if apply_one(
                    *prop,
                    val,
                    &mut stop_style,
                    &calc_ctx,
                    &color_ctx,
                    &mut exact_colors,
                    &mut cc_props,
                ) {
                    written.insert(*prop);
                }
            }
            // 仅当本停点自身显式声明某侧 `border-*-style` 时在编译期执行该侧宽度归零/恢复；
            // 仅声明 `border-*-width` 的停点保留声明宽度，交由全层合成后的
            // `resync_animated_border_widths` 按最终胜出样式统一判定。
            for (s_prop, w_prop, cur_style, width_slot) in [
                (
                    StandardProperty::BorderTopStyle,
                    StandardProperty::BorderTopWidth,
                    stop_style.paint.border_style.top,
                    &mut stop_style.layout.border_width.top,
                ),
                (
                    StandardProperty::BorderRightStyle,
                    StandardProperty::BorderRightWidth,
                    stop_style.paint.border_style.right,
                    &mut stop_style.layout.border_width.right,
                ),
                (
                    StandardProperty::BorderBottomStyle,
                    StandardProperty::BorderBottomWidth,
                    stop_style.paint.border_style.bottom,
                    &mut stop_style.layout.border_width.bottom,
                ),
                (
                    StandardProperty::BorderLeftStyle,
                    StandardProperty::BorderLeftWidth,
                    stop_style.paint.border_style.left,
                    &mut stop_style.layout.border_width.left,
                ),
            ] {
                if written.contains(s_prop) {
                    if cur_style.suppresses_border_width() {
                        *width_slot = FixedPx::ZERO;
                    } else if !written.contains(w_prop) {
                        *width_slot = base_style.unzeroed_border_width_side(w_prop);
                    }
                }
            }

            // 5. 写入已注册 `@property` 自定义属性停点值。
            for (cid, val_text) in resolved_custom {
                Arc::make_mut(
                    stop_style
                        .slots
                        .get_or_insert_with(|| Arc::new(RegisteredProps::default())),
                )
                .values
                .insert(cid, CustomPropValue::Valid(val_text));
                written_custom_set.insert(cid);
            }

            animated_standard = animated_standard.union(written);
            animated_custom_set.extend(written_custom_set.iter().copied());
            stops.push(CompiledKeyframeStop {
                offset_bp,
                style: stop_style,
                written,
                written_custom: written_custom_set.into_iter().collect(),
                timing_override,
            });
        }

        let animated_custom: Vec<CustomPropId> = animated_custom_set.into_iter().collect();
        let mut categories = AnimCategoryFlags::NONE;
        for &prop in super::animate::all_animatable_standard_props() {
            if animated_standard.contains(prop) {
                categories = categories.union(anim_category(AnimatableProp::Standard(prop)));
            }
        }
        if !animated_custom.is_empty() {
            categories = categories.union(AnimCategoryFlags::PAINT);
        }

        Self {
            name: kf.name.clone(),
            stops,
            animated_standard,
            animated_custom,
            categories,
            viewport_used: vp_scope.finish(),
        }
    }
}

fn apply_direction(direction: AnimationDirectionVal, iter_idx: u64, raw_p: f64) -> (f64, bool) {
    let reversed = match direction {
        AnimationDirectionVal::Normal => false,
        AnimationDirectionVal::Reverse => true,
        AnimationDirectionVal::Alternate => iter_idx % 2 == 1,
        AnimationDirectionVal::AlternateReverse => iter_idx.is_multiple_of(2),
    };
    if reversed {
        (1.0 - raw_p, true)
    } else {
        (raw_p, false)
    }
}

/// 在给定已流逝毫秒数 `elapsed_ms` 处按 CSS Animations Level 1 采样单层关键帧时间线，并写入 `dst`。
///
/// 遵循逐属性停点包络规则：缺失 `0%` 或 `100%` 的属性自动以 `base_style` 合成隐式端点，
/// 段级缓动优先采用起点停点上的 `animation-timing-function` 覆写，否则回落至 `layer.timing_function`。
/// 本函数作为独立入口在本次采样实际写入（`res.applied == true`）后立即执行 `currentColor` 与
/// `border-*-width` 重同步；多层叠加场景应调用 [`evaluate_keyframe_timeline_layer`] 并在全层及过渡
/// 合成后统一执行一次重同步。
pub fn evaluate_keyframe_timeline(
    timeline: &CompiledKeyframeTimeline,
    base_style: &ComputedStyle,
    layer: &ResolvedAnimationLayer,
    elapsed_ms: f64,
    env: &Environment,
    dst: &mut ComputedStyle,
) -> KeyframeEvalResult {
    let res = evaluate_keyframe_timeline_layer(timeline, base_style, layer, elapsed_ms, dst);
    if res.applied {
        if res.written.contains(StandardProperty::Color) {
            resync_animated_current_color(dst, env, res.written);
        }
        resync_animated_border_widths(dst, base_style, res.written);
    }
    res
}

/// 采样单层关键帧时间线并写入 `dst`，不执行跨层依赖的 `currentColor` / `border-*-width` 后处理。
///
/// 供多动画层叠加引擎（`MotionEngine`）按 CSS Cascade 5 逐层写入，全部关键帧层与过渡合并完成后
/// 再以累计掩码统一调用一次 `resync_animated_current_color` 与 `resync_animated_border_widths`，
/// 避免后层无关动画（如 `opacity`）误覆盖前层已写入的 `border-*-width` 或 `currentColor`。
pub fn evaluate_keyframe_timeline_layer(
    timeline: &CompiledKeyframeTimeline,
    base_style: &ComputedStyle,
    layer: &ResolvedAnimationLayer,
    elapsed_ms: f64,
    dst: &mut ComputedStyle,
) -> KeyframeEvalResult {
    let paused = layer.play_state == AnimationPlayStateVal::Paused;
    let delay = f64::from(layer.delay_ms);
    let duration = f64::from(layer.duration_ms.max(0));
    let active_duration = match layer.iteration_count {
        AnimationIterationCountVal::Infinite => {
            if duration > 0.0 {
                f64::INFINITY
            } else {
                0.0
            }
        }
        AnimationIterationCountVal::Finite(count) => {
            let n = count.to_f64().max(0.0);
            if n == 0.0 || duration == 0.0 {
                0.0
            } else {
                duration * n
            }
        }
    };

    let (directed_p, before_flag, active, finished) = if elapsed_ms < delay {
        let should_fill = matches!(
            layer.fill_mode,
            AnimationFillModeVal::Backwards | AnimationFillModeVal::Both
        );
        if !should_fill {
            return KeyframeEvalResult {
                active: !paused,
                applied: false,
                finished: false,
                affected_categories: AnimCategoryFlags::NONE,
                written: WrittenProperties::EMPTY,
            };
        }
        let (dp, reversed) = apply_direction(layer.direction, 0, 0.0);
        (dp, !reversed, !paused, false)
    } else if active_duration.is_finite() && elapsed_ms >= delay + active_duration {
        let should_fill = matches!(
            layer.fill_mode,
            AnimationFillModeVal::Forwards | AnimationFillModeVal::Both
        );
        if !should_fill {
            return KeyframeEvalResult {
                active: false,
                applied: false,
                finished: true,
                affected_categories: AnimCategoryFlags::NONE,
                written: WrittenProperties::EMPTY,
            };
        }
        let (iter_idx, raw_p) = match layer.iteration_count {
            AnimationIterationCountVal::Infinite => (0u64, 1.0),
            AnimationIterationCountVal::Finite(count) => {
                let n = count.to_f64().max(0.0);
                if n <= 0.0 {
                    (0, 0.0)
                } else if n.fract() == 0.0 {
                    ((n as u64).saturating_sub(1), 1.0)
                } else {
                    (n.floor() as u64, n.fract())
                }
            }
        };
        let (dp, reversed) = apply_direction(layer.direction, iter_idx, raw_p);
        (dp, reversed, false, true)
    } else {
        let active_time = (elapsed_ms - delay).max(0.0);
        let iter_float = if duration > 0.0 {
            active_time / duration
        } else {
            1.0
        };
        let iter_idx = iter_float.floor().max(0.0) as u64;
        let raw_p = (iter_float - (iter_idx as f64)).clamp(0.0, 1.0);
        let (dp, _) = apply_direction(layer.direction, iter_idx, raw_p);
        (dp, false, !paused, false)
    };

    let sample_prop = |prop: AnimatableProp,
                       has_stop: &dyn Fn(&CompiledKeyframeStop) -> bool,
                       dst: &mut ComputedStyle| {
        // 按 Web Animations 1 / CSS Animations 1 选取包含 `directed_p` 的有效非零跨度区间 `[s0, s1]`，
        // 保证停点边界处（如 `0%`/`50%`/`100%`）仍完整执行 `step-start`、`steps(..., jump-start/both)`
        // 与非 `[0, 1]` 端点 `linear(...)` 缓动采样。
        let mut prev_idx: Option<usize> = None;
        let mut next_idx: Option<usize> = None;
        if directed_p >= 1.0 - 1e-12 {
            for (idx, stop) in timeline.stops.iter().enumerate() {
                if !has_stop(stop) {
                    continue;
                }
                let off = stop.offset();
                if off < 1.0 - 1e-12 {
                    prev_idx = Some(idx);
                } else {
                    next_idx = Some(idx);
                }
            }
        } else {
            for (idx, stop) in timeline.stops.iter().enumerate() {
                if !has_stop(stop) {
                    continue;
                }
                let off = stop.offset();
                if off <= directed_p + 1e-12 {
                    prev_idx = Some(idx);
                } else if next_idx.is_none() {
                    next_idx = Some(idx);
                }
            }
        }
        let (s0_off, s0_style, s0_easing) = match prev_idx {
            Some(i) => {
                let st = &timeline.stops[i];
                (
                    st.offset(),
                    &st.style,
                    st.timing_override.as_ref().unwrap_or(&layer.easing),
                )
            }
            None => (0.0, base_style, &layer.easing),
        };
        let (s1_off, s1_style) = match next_idx {
            Some(i) => {
                let st = &timeline.stops[i];
                (st.offset(), &st.style)
            }
            None => (1.0, base_style),
        };
        let span = s1_off - s0_off;
        if span <= 1e-12 {
            copy_property_value(s1_style, prop, dst);
        } else {
            let local_p = ((directed_p - s0_off) / span).clamp(0.0, 1.0);
            let eased = s0_easing.sample(local_p, before_flag);
            interpolate_property_into(s0_style, s1_style, prop, eased, true, dst);
        }
    };

    let mut written = WrittenProperties::EMPTY;
    let mut cats = AnimCategoryFlags::NONE;
    for &prop in super::animate::all_animatable_standard_props() {
        if !timeline.animated_standard.contains(prop) {
            continue;
        }
        let ap = AnimatableProp::Standard(prop);
        sample_prop(ap, &|s| s.written.contains(prop), dst);
        written.insert(prop);
        cats = cats.union(anim_category(ap));
    }
    for &cid in &timeline.animated_custom {
        let ap = AnimatableProp::Custom(cid);
        sample_prop(ap, &|s| s.written_custom.contains(&cid), dst);
        cats = cats.union(AnimCategoryFlags::PAINT);
    }

    KeyframeEvalResult {
        active,
        applied: !written.is_empty() || !timeline.animated_custom.is_empty(),
        finished,
        affected_categories: cats,
        written,
    }
}

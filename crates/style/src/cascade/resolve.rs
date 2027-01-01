//! CSS 级联决胜与计算样式求值引擎（`Resolve` 阶段核心）。
//!
//! 严格按 CSS 依赖拓扑顺序执行：
//! 1. 跨样式表构建全原点层次化 `OriginLayerTable`，匹配活动 `@property` 与命中规则声明；
//! 2. 自定义属性（`--*`）迭代活跃图归约 + Tarjan SCC 循环检测与记号级 `var()`/`attr()` 代换；
//! 3. `direction` 优先求值（不受 `all` 简写影响，可使用 `var()` 与 `inherit`）；
//! 4. 按 `direction` 统一展开简写并映射逻辑属性到物理长手，处理 `revert` / `revert-layer`；
//! 5. `color-scheme` 与 `font-size` 求值（仅绝对单位乘 `text_scale`，杜绝 `rem`/`em` 双重缩放），
//!    并完成依赖 `em` / `light-dark()` 的已注册 `@property` 最终求值；
//! 6. `color` 求值（自身 `currentColor` 取父级计算色）与其余全部物理长手求值；
//! 7. used-value 修正（`border-style: none|hidden` 边框宽度归零与 `forced-colors` 强制配色）。

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use super::calc_eval::{CalcContext, computed_line_height_px};
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, Inherited};
use super::deps::MatchDepRecorder;
use super::facts::{Environment, Facts, ResolveError};
use super::matcher_conditions::resolve_container_unit_basis_opt;
use super::property::{CustomPropId, PropertyId, StandardProperty};
#[cfg(feature = "runtime-css")]
use super::resolve_custom::{CustomResolver, resolve_direction};
#[cfg(any(test, feature = "cssom-trace"))]
use super::resolve_format::format_computed_property_default;
use super::resolve_inherit::reapply_current_color_expr;
#[cfg(any(test, feature = "cssom-trace"))]
use super::resolve_layers::apply_layer_list_normalization;
use super::resolve_layers::normalize_typed_bg_layers;
#[cfg(any(test, feature = "cssom-trace"))]
use super::resolve_reset::apply_animation_duration_resolution;
use super::resolve_reset::{
    apply_border_style_width_zeroing, apply_default_current_color_slots, apply_forced_colors,
    apply_overflow_normalization, canonicalize_sparse_blocks, compute_used_color_scheme,
    effective_system_colors, evaluated_color_from_parts, initial_style_from_inherited,
    parent_evaluated_color,
};
use super::resolve_slot::{PendingShorthandCache, eval_physical_slot};
#[cfg(feature = "runtime-css")]
use super::resolve_var::winning_candidate_var_raw;
#[cfg(not(feature = "runtime-css"))]
use super::resolve_var_static::StaticCustomResolver;
use super::sheet::{
    CascadeKey, CascadeSpecificity, OriginLayerTable, RegisteredProperty, StyleLayers,
};
use super::shorthand::{ExpandedDecl, canonical_physical_prop, expand_to_physical_into};
use super::types::{ColorRgba, FixedPx, ForcedColorAdjust, ForcedColorsPref, MathF64};
use super::value::Decl;
use super::written::{CoreResolveResult, SlotEvalOutcome, WrittenTracker};
pub use super::written::{PropertyTrace, ResolveOutput, ResolveTrace, WrittenProperties};
use super::{Importance, InlineDecl, Origin};

/// `var()` 嵌套展开最大深度（防止指数级展开 DoS）。
pub(crate) const MAX_VAR_DEPTH: usize = 64;

/// 单次 `var()` 展开结果的最大字节上限（防止自定义属性指数级膨胀）。
pub(crate) const MAX_VAR_EXPANDED_BYTES: usize = 65_536;

/// 单次 `var()` / `attr()` 替换或依赖遍历允许的最大展开步数（防止零输出指数级二元 DAG DoS）。
pub(crate) const MAX_SUBST_STEPS: usize = 4_096;

/// 单元素自定义属性槽位累计最大字节数（1 MiB，防止大批量 64 KB 自定义属性放大单元素内存）。
pub(crate) const MAX_ELEMENT_CUSTOM_PROP_BYTES: usize = 1_048_576;

#[derive(Clone)]
pub(crate) struct RawCandidate {
    pub(crate) key: CascadeKey,
    pub(crate) logical_layer: u32,
    pub(crate) decl: Decl,
    pub(crate) label: Option<String>,
    pub(crate) from_default_sheet: bool,
}

#[derive(Clone)]
pub(super) struct PhysicalCandidate {
    pub(super) key: CascadeKey,
    pub(super) logical_layer: u32,
    pub(super) expanded: ExpandedDecl,
    pub(super) label: Option<String>,
    pub(super) from_default_sheet: bool,
}

/// 按 [`StandardProperty`] 枚举下标直接寻址的复用槽位表（消除每元素 `BTreeMap` 节点分配）。
struct PhysicalSlotTable {
    slots: Vec<Vec<PhysicalCandidate>>,
    touched: Vec<StandardProperty>,
}

impl PhysicalSlotTable {
    fn new() -> Self {
        let count = StandardProperty::ALL.len();
        let mut slots = Vec::with_capacity(count);
        slots.resize_with(count, Vec::new);
        Self {
            slots,
            touched: Vec::with_capacity(32),
        }
    }

    #[inline]
    fn push(&mut self, prop: StandardProperty, cand: PhysicalCandidate) {
        let slot = &mut self.slots[prop as usize];
        if slot.is_empty() {
            self.touched.push(prop);
        }
        slot.push(cand);
    }

    #[inline]
    fn get(&self, prop: StandardProperty) -> Option<&[PhysicalCandidate]> {
        let slot = &self.slots[prop as usize];
        (!slot.is_empty()).then_some(slot.as_slice())
    }

    #[inline]
    fn contains_key(&self, prop: StandardProperty) -> bool {
        !self.slots[prop as usize].is_empty()
    }

    fn sort_touched(&mut self) {
        self.touched.sort_unstable();
    }

    fn clear(&mut self) {
        for prop in self.touched.drain(..) {
            let slot = &mut self.slots[prop as usize];
            slot.clear();
            if slot.capacity() > 64 {
                slot.shrink_to(16);
            }
        }
        if self.touched.capacity() > 128 {
            self.touched.shrink_to(64);
        }
    }
}

/// 线程局部复用求值暂存区（可重入、早退/panic 自动清空）。
struct CascadeScratch {
    raw_standard: Vec<RawCandidate>,
    direction_cands: Vec<RawCandidate>,
    physical_slots: PhysicalSlotTable,
    expanded_decls: Vec<ExpandedDecl>,
}

impl CascadeScratch {
    fn new() -> Self {
        Self {
            raw_standard: Vec::with_capacity(64),
            direction_cands: Vec::with_capacity(4),
            physical_slots: PhysicalSlotTable::new(),
            expanded_decls: Vec::with_capacity(8),
        }
    }

    fn clear(&mut self) {
        self.raw_standard.clear();
        if self.raw_standard.capacity() > 512 {
            self.raw_standard.shrink_to(128);
        }
        self.direction_cands.clear();
        if self.direction_cands.capacity() > 32 {
            self.direction_cands.shrink_to(8);
        }
        self.physical_slots.clear();
        self.expanded_decls.clear();
        if self.expanded_decls.capacity() > 64 {
            self.expanded_decls.shrink_to(16);
        }
    }
}

thread_local! {
    static CASCADE_SCRATCH: RefCell<CascadeScratch> = RefCell::new(CascadeScratch::new());
}

enum ScratchLease<'a> {
    Borrowed(std::cell::RefMut<'a, CascadeScratch>),
    Owned(Box<CascadeScratch>),
}

struct ScratchGuard<'a>(ScratchLease<'a>);

impl<'a> ScratchGuard<'a> {
    fn acquire(cell: &'a RefCell<CascadeScratch>) -> Self {
        match cell.try_borrow_mut() {
            Ok(borrow) => Self(ScratchLease::Borrowed(borrow)),
            Err(_) => Self(ScratchLease::Owned(Box::new(CascadeScratch::new()))),
        }
    }
}

impl Deref for ScratchGuard<'_> {
    type Target = CascadeScratch;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            ScratchLease::Borrowed(b) => b,
            ScratchLease::Owned(o) => o,
        }
    }
}

impl DerefMut for ScratchGuard<'_> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        match &mut self.0 {
            ScratchLease::Borrowed(b) => b,
            ScratchLease::Owned(o) => o,
        }
    }
}

impl Drop for ScratchGuard<'_> {
    fn drop(&mut self) {
        self.deref_mut().clear();
    }
}

/// 不带追踪信息的生产求值入口。
pub(crate) fn resolve_layers_inner(
    layers: &StyleLayers<'_>,
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
) -> Result<ComputedStyle, ResolveError> {
    let core = resolve_layers_core(
        layers,
        (0, 0),
        (0, 0),
        &[],
        facts,
        inherited,
        parent_style,
        env,
        false,
        None,
    )?;
    Ok(core.trace.style)
}

/// 不带追踪信息但返回写入属性掩码的求值入口。
pub(crate) fn resolve_layers_with_written_inner(
    layers: &StyleLayers<'_>,
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
) -> Result<ResolveOutput, ResolveError> {
    resolve_layers_with_defaults_inner(
        layers,
        (0, 0),
        (0, 0),
        &[],
        facts,
        inherited,
        parent_style,
        env,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_layers_with_defaults_inner(
    layers: &StyleLayers<'_>,
    default_counts: (usize, usize),
    ancestor_counts: (usize, usize),
    ephemeral_custom_props: &[(CustomPropId, &str)],
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
    dep_recorder: Option<&mut MatchDepRecorder>,
) -> Result<ResolveOutput, ResolveError> {
    let primary = resolve_layers_core(
        layers,
        default_counts,
        ancestor_counts,
        ephemeral_custom_props,
        facts,
        inherited,
        parent_style,
        env,
        false,
        dep_recorder,
    )?;
    Ok(ResolveOutput::new(
        primary.trace.style,
        primary.written,
        primary.written_explicit,
        primary.written_non_default,
        primary.inherited_forwarded,
        primary.read_parent_non_inherited,
        primary.viewport_used,
    ))
}

/// 带完整追踪信息的求值入口（供诊断工具与语料核对测试使用）。
#[cfg(any(test, feature = "cssom-trace"))]
pub(crate) fn resolve_layers_with_trace_inner(
    layers: &StyleLayers<'_>,
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
    record_trace: bool,
) -> Result<ResolveTrace, ResolveError> {
    let core = resolve_layers_core(
        layers,
        (0, 0),
        (0, 0),
        &[],
        facts,
        inherited,
        parent_style,
        env,
        record_trace,
        None,
    )?;
    Ok(core.trace)
}

fn validate_inline_for_current(inline: &[InlineDecl]) -> Result<(), ResolveError> {
    #[cfg(feature = "runtime-css")]
    {
        let mut memo = super::capability_resolve::CurrentDeclMemo::default();
        for &entry in inline {
            if !entry.is_checked_current() {
                super::capability_resolve::check_compiled_decl_for_current_memoized(
                    entry.decl(),
                    super::capability::RuleTargetContext::INLINE,
                    &mut memo,
                )?;
            }
        }
        Ok(())
    }
    #[cfg(not(feature = "runtime-css"))]
    {
        for &entry in inline {
            if !entry.is_checked_current() {
                return Err(super::capability::CapabilityError::new(
                    "inline declaration",
                    super::capability::CapabilityStatus::Unsupported {
                        reason: super::capability::cap_reason!(
                            "unchecked inline declaration cannot enter CURRENT resolve without the `runtime-css` feature"
                        ),
                        suggestion: super::capability::cap_hint!(
                            "construct inline declarations via `InlineDecl::from_typed_*`, `from_static_decls_cached`, or `parse_single_property(..., CURRENT)`"
                        ),
                    },
                )
                .into());
            }
        }
        Ok(())
    }
}

fn collect_inline_candidates(
    inline: &[InlineDecl],
    is_current: bool,
    inline_ll: u32,
    raw_custom: &mut BTreeMap<CustomPropId, Vec<RawCandidate>>,
    raw_standard: &mut Vec<RawCandidate>,
) -> Result<(), ResolveError> {
    #[cfg(feature = "runtime-css")]
    let mut memo = super::capability_resolve::CurrentDeclMemo::default();
    for (idx, &entry) in inline.iter().enumerate() {
        let decl = entry.decl();
        if is_current {
            if !entry.is_checked_current() {
                #[cfg(feature = "runtime-css")]
                super::capability_resolve::check_compiled_decl_for_current_memoized(
                    decl,
                    super::capability::RuleTargetContext::INLINE,
                    &mut memo,
                )?;
                #[cfg(not(feature = "runtime-css"))]
                return Err(super::capability::CapabilityError::new(
                    "inline declaration",
                    super::capability::CapabilityStatus::Unsupported {
                        reason: super::capability::cap_reason!(
                            "unchecked inline declaration cannot enter CURRENT resolve without the `runtime-css` feature"
                        ),
                        suggestion: super::capability::cap_hint!(
                            "construct inline declarations via `InlineDecl::from_typed_*`, `from_static_decls_cached`, or `parse_single_property(..., CURRENT)`"
                        ),
                    },
                )
                .into());
            }
        } else {
            #[cfg(feature = "runtime-css")]
            if !super::capability_resolve::allows_inline_decl_in_full_cascade(decl) {
                continue;
            }
            #[cfg(not(feature = "runtime-css"))]
            if let PropertyId::Standard(p) = decl.property
                && p.is_rejected_in_full_cascade()
            {
                continue;
            }
        }
        let importance = if decl.important {
            Importance::Important
        } else {
            Importance::Normal
        };
        let key = CascadeKey::new(
            Origin::Inline,
            importance,
            0,
            CascadeSpecificity::ZERO,
            0,
            0,
            idx as u32,
        );
        let cand = RawCandidate {
            key,
            logical_layer: inline_ll,
            decl,
            label: None,
            from_default_sheet: false,
        };
        match decl.property {
            PropertyId::Custom(id) => raw_custom.entry(id).or_default().push(cand),
            PropertyId::Standard(_) => raw_standard.push(cand),
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn resolve_layers_core(
    layers: &StyleLayers<'_>,
    default_counts: (usize, usize),
    ancestor_counts: (usize, usize),
    ephemeral_custom_props: &[(CustomPropId, &str)],
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
    record_trace: bool,
    dep_recorder: Option<&mut MatchDepRecorder>,
) -> Result<CoreResolveResult, ResolveError> {
    CASCADE_SCRATCH.with(|cell| {
        let vp_scope = super::viewport_deps::ViewportUseScope::enter();
        let mut scratch = ScratchGuard::acquire(cell);
        let mut res = resolve_layers_core_with_scratch(
            layers,
            default_counts,
            ancestor_counts,
            ephemeral_custom_props,
            facts,
            inherited,
            parent_style,
            env,
            record_trace,
            dep_recorder,
            &mut scratch,
        )?;
        res.viewport_used = vp_scope.finish();
        Ok(res)
    })
}

#[allow(clippy::too_many_arguments)]
fn resolve_layers_core_with_scratch(
    layers: &StyleLayers<'_>,
    default_counts: (usize, usize),
    ancestor_counts: (usize, usize),
    ephemeral_custom_props: &[(CustomPropId, &str)],
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
    record_trace: bool,
    mut dep_recorder: Option<&mut MatchDepRecorder>,
    scratch: &mut CascadeScratch,
) -> Result<CoreResolveResult, ResolveError> {
    #[cfg(not(any(test, feature = "cssom-trace")))]
    let record_trace = {
        let _ = record_trace;
        false
    };
    // `CURRENT` 档位下在构层与规则匹配前对全部未审核样式表执行 fail-closed 准入检查。
    let is_current = env.capability.profile() == super::capability::CapabilityProfile::Current;
    if is_current {
        #[cfg(feature = "runtime-css")]
        super::capability_resolve::check_layers_for_current(layers)?;
        #[cfg(not(feature = "runtime-css"))]
        for sheet in layers
            .base
            .iter()
            .chain(layers.components)
            .chain(layers.utilities)
        {
            if !sheet.data.checked_current {
                return Err(super::capability::CapabilityError::new(
                    "stylesheet",
                    super::capability::CapabilityStatus::Unsupported {
                        reason: super::capability::cap_reason!(
                            "unchecked stylesheet cannot enter CURRENT resolve without the `runtime-css` feature"
                        ),
                        suggestion: super::capability::cap_hint!(
                            "compile the stylesheet under `CapabilityMatrix::CURRENT` or enable `runtime-css`"
                        ),
                    },
                )
                .into());
            }
        }
    }

    // 阶段 1a：跨全部原点预收集活动 `@property` 注册，确保 `@container style(--typed: ...)` 在规则匹配期
    // 无论 `@property` 声明位于前后样式表都能按最终注册语法求值。
    let layer_table = OriginLayerTable::build(layers, env);
    let has_any_props = layers
        .base
        .iter()
        .chain(layers.components)
        .chain(layers.utilities)
        .any(|s| !s.data.properties.is_empty());
    let (prop_defs, prop_initial_asts): (
        BTreeMap<CustomPropId, RegisteredProperty>,
        BTreeMap<CustomPropId, Arc<zenui_css_ir::value::CssValue>>,
    ) = if has_any_props {
        let mut prop_defs_ranked: BTreeMap<CustomPropId, super::sheet::RankedPropDef> =
            BTreeMap::new();
        for (origin, sheets) in [
            (Origin::Base, layers.base),
            (Origin::Components, layers.components),
            (Origin::Utilities, layers.utilities),
        ] {
            layer_table.collect_origin_properties(origin, sheets, env, &mut prop_defs_ranked);
        }
        let mut defs = BTreeMap::new();
        let mut asts = BTreeMap::new();
        for (k, (_, v, ast)) in prop_defs_ranked {
            defs.insert(k, v);
            if let Some(a) = ast {
                asts.insert(k, a);
            }
        }
        (defs, asts)
    } else {
        (BTreeMap::new(), BTreeMap::new())
    };
    #[cfg(feature = "runtime-css")]
    let _ = &prop_initial_asts;

    // 阶段 1b：跨样式表收集全部命中规则声明。
    let mut raw_custom: BTreeMap<CustomPropId, Vec<RawCandidate>> = BTreeMap::new();
    let raw_standard = &mut scratch.raw_standard;
    let mut matched_specificity: BTreeMap<String, CascadeSpecificity> = BTreeMap::new();

    for (origin, sheets, default_cnt, ancestor_cnt) in [
        (Origin::Base, layers.base, default_counts.0, 0),
        (
            Origin::Components,
            layers.components,
            default_counts.1,
            ancestor_counts.0,
        ),
        (Origin::Utilities, layers.utilities, 0, ancestor_counts.1),
    ] {
        layer_table.collect_origin_sheets(
            origin,
            sheets,
            default_cnt,
            ancestor_cnt,
            facts,
            inherited,
            &prop_defs,
            env,
            &mut raw_custom,
            raw_standard,
            &mut matched_specificity,
            record_trace,
            dep_recorder.as_deref_mut(),
        );
    }

    // Inline 声明：元素内联 `style="..."` 仅作用于元素本体，绝不直接作用于
    // `::before`/`::after`/`::placeholder`/`::selection` 等伪元素（可继承属性经 `Inherited` 传递）。
    if facts.pseudo_element.is_none() {
        let inline_ll = layer_table.inline_logical_layer();
        collect_inline_candidates(
            layers.inline,
            is_current,
            inline_ll,
            &mut raw_custom,
            raw_standard,
        )?;
    } else if is_current && !layers.inline.is_empty() {
        validate_inline_for_current(layers.inline)?;
    }

    // 阶段 2：求值自定义属性（确定性活跃依赖图 + Tarjan SCC 循环检测 + 记号级 `var()`/`attr()` 代换）。
    let mut sheet_theme_defaults: BTreeMap<CustomPropId, &str> = BTreeMap::new();
    #[cfg(not(feature = "runtime-css"))]
    let mut sheet_theme_defaults_ast: BTreeMap<CustomPropId, &zenui_css_ir::value::CssValue> =
        BTreeMap::new();
    for sheet in layers
        .base
        .iter()
        .chain(layers.components)
        .chain(layers.utilities)
    {
        for (id, val) in sheet.data.theme_defaults.iter() {
            sheet_theme_defaults.insert(*id, val.as_ref());
        }
        #[cfg(not(feature = "runtime-css"))]
        for (id, val) in sheet.data.theme_defaults_ast.iter() {
            sheet_theme_defaults_ast.insert(*id, val);
        }
    }
    let ephemeral_map: BTreeMap<CustomPropId, &str> = if facts.pseudo_element.is_none() {
        ephemeral_custom_props.iter().copied().collect()
    } else {
        BTreeMap::new()
    };
    #[cfg(feature = "runtime-css")]
    let mut custom_state = CustomResolver::new(
        &prop_defs,
        &raw_custom,
        &sheet_theme_defaults,
        &ephemeral_map,
        facts,
        inherited,
        parent_style,
        env,
    );
    #[cfg(not(feature = "runtime-css"))]
    let mut custom_state = StaticCustomResolver::new(
        &prop_defs,
        &prop_initial_asts,
        &raw_custom,
        &sheet_theme_defaults,
        &sheet_theme_defaults_ast,
        &ephemeral_map,
        facts,
        inherited,
        parent_style,
        env,
    );
    custom_state.resolve_all()?;

    // 阶段 3：求值 `direction`（独立于 `all` 简写，可使用 `var()` 与 `inherit`）。
    let mut tracker = WrittenTracker::new(inherited.written_inherited);
    let direction_cands = &mut scratch.direction_cands;
    for c in raw_standard.iter() {
        if c.decl.property == PropertyId::Standard(StandardProperty::Direction) {
            direction_cands.push(c.clone());
        }
    }
    #[cfg(feature = "runtime-css")]
    let (resolved_dir, dir_author_won, dir_trace) = resolve_direction(
        direction_cands,
        &custom_state,
        facts,
        inherited,
        inherited.from_parent || parent_style.is_some(),
        env,
        record_trace,
    )?;
    #[cfg(not(feature = "runtime-css"))]
    let (resolved_dir, dir_author_won, dir_trace) = custom_state.resolve_direction_static(
        direction_cands,
        inherited,
        inherited.from_parent || parent_style.is_some(),
        env,
        record_trace,
    )?;
    tracker.record(
        StandardProperty::Direction,
        SlotEvalOutcome::new(dir_author_won, dir_author_won, false),
    );

    // 阶段 4：按已解析的 `direction` 统一展开简写并映射逻辑属性到物理长手。
    let physical_slots = &mut scratch.physical_slots;
    let expanded_buf = &mut scratch.expanded_decls;
    for cand in raw_standard.iter() {
        let PropertyId::Standard(std_prop) = cand.decl.property else {
            continue;
        };
        if std_prop == StandardProperty::Direction {
            continue;
        }
        if !std_prop.is_shorthand() {
            let target = canonical_physical_prop(std_prop, resolved_dir);
            let value = cand.decl.value.to_css_value_cow();
            let raw_var_text = cand.decl.value.raw_var_text_ref().map(Cow::Borrowed);
            let direct_var_id = cand.decl.value.direct_var().and_then(|(_, id)| id);
            let has_var_or_attr = cand.decl.value.has_var_or_attr();
            physical_slots.push(
                target,
                PhysicalCandidate {
                    key: cand.key,
                    logical_layer: cand.logical_layer,
                    expanded: ExpandedDecl::Direct {
                        target,
                        value,
                        raw_var_text,
                        direct_var_id,
                        has_var_or_attr,
                    },
                    label: cand.label.clone(),
                    from_default_sheet: cand.from_default_sheet,
                },
            );
            continue;
        }
        let css_val = cand.decl.value.to_css_value_cow();
        let raw_var = cand.decl.value.raw_var_text_ref();
        expand_to_physical_into(
            std_prop,
            css_val,
            raw_var,
            resolved_dir,
            env.capability,
            expanded_buf,
        );
        for expanded in expanded_buf.drain(..) {
            let target = match &expanded {
                ExpandedDecl::Direct { target, .. } => *target,
                ExpandedDecl::PendingShorthand { target, .. } => *target,
            };
            physical_slots.push(
                target,
                PhysicalCandidate {
                    key: cand.key,
                    logical_layer: cand.logical_layer,
                    expanded,
                    label: cand.label.clone(),
                    from_default_sheet: cand.from_default_sheet,
                },
            );
        }
    }
    physical_slots.sort_touched();

    let mut style = initial_style_from_inherited(inherited, resolved_dir, is_current);

    let mut prop_traces: BTreeMap<String, PropertyTrace> = BTreeMap::new();
    if let Some(tr) = dir_trace {
        prop_traces.insert("direction".to_owned(), tr);
    }
    let mut exact_colors: BTreeMap<StandardProperty, EvaluatedColor> = BTreeMap::new();
    let mut current_color_props: BTreeSet<StandardProperty> = BTreeSet::new();

    // 阶段 5a：求值 `color-scheme`，确定本元素 `light-dark()` 生效配色方案。
    let initial_root_fs_px = inherited
        .root_font_size_px
        .map_or_else(|| env.scaled_root_font_size().to_f64_px(), MathF64::to_f64);
    let initial_root_lh_px = inherited
        .root_line_height_px
        .map_or(initial_root_fs_px * 1.2, MathF64::to_f64);
    let parent_lh_px = computed_line_height_px(
        inherited.line_height,
        inherited.line_height_exact(),
        inherited.font_size.to_f64_px(),
    );
    let (outer_cq_w, outer_cq_h) = resolve_container_unit_basis_opt(facts, inherited);
    let cq_w_px = outer_cq_w.map_or(env.viewport_width.to_f64_px(), FixedPx::to_f64_px);
    let cq_h_px = outer_cq_h.map_or(env.viewport_height.to_f64_px(), FixedPx::to_f64_px);
    let cq_w_fallback = outer_cq_w.is_none();
    let cq_h_fallback = outer_cq_h.is_none();
    let base_calc_ctx = CalcContext {
        root_font_size_px: initial_root_fs_px,
        elem_font_size_px: inherited.font_size.to_f64_px(),
        root_line_height_px: initial_root_lh_px,
        elem_line_height_px: parent_lh_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_w_px),
        container_height_px: Some(cq_h_px),
        cq_w_is_viewport_fallback: cq_w_fallback,
        cq_h_is_viewport_fallback: cq_h_fallback,
        track_viewport_use: true,
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let inherited_scheme =
        compute_used_color_scheme(inherited.color_scheme.as_deref(), env.color_scheme);
    let bootstrap_color_ctx = ColorEvalCtx {
        current_color: parent_evaluated_color(inherited, env, inherited_scheme),
        system_colors: effective_system_colors(env, inherited_scheme),
        used_color_scheme: inherited_scheme,
        calc: base_calc_ctx,
    };
    #[cfg(feature = "runtime-css")]
    let mut cyclic_shorthand_keys: BTreeSet<CascadeKey> = BTreeSet::new();
    #[cfg(not(feature = "runtime-css"))]
    let cyclic_shorthand_keys: BTreeSet<CascadeKey> = BTreeSet::new();
    let mut pending_shorthand_cache: PendingShorthandCache = BTreeMap::new();
    if let Some(cands) = physical_slots.get(StandardProperty::ForcedColorAdjust) {
        let outcome = eval_physical_slot(
            StandardProperty::ForcedColorAdjust,
            cands,
            &mut style,
            &custom_state,
            &base_calc_ctx,
            &bootstrap_color_ctx,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &cyclic_shorthand_keys,
            &mut pending_shorthand_cache,
            &mut exact_colors,
            &mut current_color_props,
            &mut prop_traces,
            record_trace,
        )?;
        tracker.record(StandardProperty::ForcedColorAdjust, outcome);
    }
    if let Some(cands) = physical_slots.get(StandardProperty::ColorScheme) {
        let outcome = eval_physical_slot(
            StandardProperty::ColorScheme,
            cands,
            &mut style,
            &custom_state,
            &base_calc_ctx,
            &bootstrap_color_ctx,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &cyclic_shorthand_keys,
            &mut pending_shorthand_cache,
            &mut exact_colors,
            &mut current_color_props,
            &mut prop_traces,
            record_trace,
        )?;
        tracker.record(StandardProperty::ColorScheme, outcome);
    }
    if env.forced_colors == ForcedColorsPref::Active
        && style.props.forced_color_adjust == ForcedColorAdjust::Auto
    {
        style.props.color_scheme = Some(Arc::from("light dark"));
        if record_trace && let Some(tr) = prop_traces.get_mut("color-scheme") {
            tr.value = "light dark".to_owned();
        }
    }
    let used_color_scheme =
        compute_used_color_scheme(style.props.color_scheme.as_deref(), env.color_scheme);
    let effective_palette = effective_system_colors(env, used_color_scheme);
    let parent_eval_color = parent_evaluated_color(inherited, env, used_color_scheme);
    let color_ctx_scheme = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: base_calc_ctx,
    };
    #[cfg(feature = "runtime-css")]
    custom_state.finalize_color_scheme_typed(&base_calc_ctx, &color_ctx_scheme)?;
    #[cfg(not(feature = "runtime-css"))]
    let _ = &color_ctx_scheme;

    // 阶段 5b：求值 `font-size`（仅绝对单位乘 `text_scale`，且 `%` 基数为父级 `font-size`、`lh` 基数为父级 `line-height`；
    // 若 `font-size` 与含字体/行高相对单位的已注册自定义属性构成循环，环上全部属性与 `font-size` 均回退）。
    let font_size_ctx = CalcContext {
        root_font_size_px: initial_root_fs_px,
        elem_font_size_px: inherited.font_size.to_f64_px(),
        root_line_height_px: initial_root_lh_px,
        elem_line_height_px: parent_lh_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_w_px),
        container_height_px: Some(cq_h_px),
        cq_w_is_viewport_fallback: cq_w_fallback,
        cq_h_is_viewport_fallback: cq_h_fallback,
        track_viewport_use: true,
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: true,
        percent_basis_px: Some(inherited.font_size.to_f64_px()),
    };
    let color_ctx_for_font = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: font_size_ctx,
    };
    if let Some(cands) = physical_slots.get(StandardProperty::FontSize) {
        #[cfg(feature = "runtime-css")]
        let mut font_size_cyclic = false;
        #[cfg(not(feature = "runtime-css"))]
        let font_size_cyclic = false;
        #[cfg(feature = "runtime-css")]
        let mut fs_cyclic_key: Option<CascadeKey> = None;
        #[cfg(not(feature = "runtime-css"))]
        let fs_cyclic_key: Option<CascadeKey> = None;
        #[cfg(feature = "runtime-css")]
        if custom_state.has_deferred_cycle_targets(true)
            && let Some((raw_fs, wrappers_fs, fs_shorthand_key, fs_win_key)) =
                winning_candidate_var_raw(
                    cands,
                    StandardProperty::FontSize,
                    &custom_state,
                    facts,
                    resolved_dir,
                    env,
                )?
        {
            if custom_state.detect_and_break_deferred_cycle(
                &raw_fs,
                &wrappers_fs,
                true,
                &base_calc_ctx,
                &color_ctx_scheme,
            )? {
                font_size_cyclic = true;
                fs_cyclic_key = Some(fs_win_key);
                if let Some(key) = fs_shorthand_key {
                    cyclic_shorthand_keys.insert(key);
                }
            }
            // CSS Variables 1 简写原子性：若同一 `font` 简写同时赢得 `font-size` 与 `line-height`，
            // 在应用 `font-size` 前预检 `line-height` 分量的 `lh` 环（不短接，确保双环两端均断环），
            // 防止半生效（`font-size` 生效而 `line-height`/`font-family` IACVT）。
            if let Some(key) = fs_shorthand_key
                && let Some(lh_cands) = physical_slots.get(StandardProperty::LineHeight)
                && let Some((raw_lh, wrappers_lh, lh_key, _)) = winning_candidate_var_raw(
                    lh_cands,
                    StandardProperty::LineHeight,
                    &custom_state,
                    facts,
                    resolved_dir,
                    env,
                )?
                && lh_key == Some(key)
                && custom_state.detect_and_break_deferred_cycle(
                    &raw_lh,
                    &wrappers_lh,
                    false,
                    &base_calc_ctx,
                    &color_ctx_scheme,
                )?
            {
                font_size_cyclic = true;
                fs_cyclic_key = Some(fs_win_key);
                cyclic_shorthand_keys.insert(key);
            }
        }
        if font_size_cyclic {
            style.text.font_size = inherited.font_size;
            let non_default = cands
                .iter()
                .find(|c| Some(c.key) == fs_cyclic_key)
                .is_none_or(|c| !c.from_default_sheet);
            tracker.record(
                StandardProperty::FontSize,
                SlotEvalOutcome::new(true, non_default, false),
            );
            #[cfg(any(test, feature = "cssom-trace"))]
            if record_trace {
                let mut matched: Vec<String> =
                    cands.iter().filter_map(|c| c.label.clone()).collect();
                matched.sort();
                matched.dedup();
                prop_traces.insert(
                    "font-size".to_owned(),
                    PropertyTrace {
                        value: format_computed_property_default(
                            StandardProperty::FontSize,
                            &style,
                            None,
                        ),
                        winner: None,
                        matched,
                        invalid_at_computed_value_time: true,
                    },
                );
            }
        } else {
            let outcome = eval_physical_slot(
                StandardProperty::FontSize,
                cands,
                &mut style,
                &custom_state,
                &font_size_ctx,
                &color_ctx_for_font,
                facts,
                inherited,
                parent_style,
                env,
                resolved_dir,
                &cyclic_shorthand_keys,
                &mut pending_shorthand_cache,
                &mut exact_colors,
                &mut current_color_props,
                &mut prop_traces,
                record_trace,
            )?;
            tracker.record(StandardProperty::FontSize, outcome);
        }
    }

    // 用当前元素最终 `font-size` 定稿仅依赖字号的 `@property`（`em`/`ex`/`ch`/`cap`/`ic`
    // 及 `:root` 下 `rem`/`rex`/`rch`/`rcap`/`ric`），供随后的 `line-height` 消费。
    let prop_root_fs_explicit = tracker.explicit.contains(StandardProperty::FontSize);
    if facts.is_root() && prop_root_fs_explicit {
        style.prop_state_mut().root_font_size_px =
            Some(MathF64::from_f64(style.text.font_size.to_f64_px()));
    }
    let final_root_fs_px = style
        .prop_state()
        .and_then(|p| p.root_font_size_px)
        .map_or(initial_root_fs_px, MathF64::to_f64);
    let eval_elem_fs_px = style.text.font_size.to_f64_px();
    let post_fs_calc_ctx = CalcContext {
        root_font_size_px: final_root_fs_px,
        elem_font_size_px: eval_elem_fs_px,
        root_line_height_px: initial_root_lh_px,
        elem_line_height_px: parent_lh_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_w_px),
        container_height_px: Some(cq_h_px),
        cq_w_is_viewport_fallback: cq_w_fallback,
        cq_h_is_viewport_fallback: cq_h_fallback,
        track_viewport_use: true,
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let color_ctx_post_fs = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: post_fs_calc_ctx,
    };
    #[cfg(feature = "runtime-css")]
    custom_state.finalize_font_rel_typed(&post_fs_calc_ctx, &color_ctx_post_fs)?;
    #[cfg(not(feature = "runtime-css"))]
    let _ = &color_ctx_post_fs;

    // 阶段 5b½：求值 `line-height`（`em`/`%` 基于自身 `font-size`，`lh` 基于父级 `line-height`；
    // 检测并打断 `line-height` 与含 `lh` 的已注册属性循环）。
    let line_height_ctx = post_fs_calc_ctx.with_percent_basis(eval_elem_fs_px);
    let color_ctx_for_lh = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: line_height_ctx,
    };
    if let Some(cands) = physical_slots.get(StandardProperty::LineHeight) {
        #[cfg(feature = "runtime-css")]
        let mut line_height_cyclic = false;
        #[cfg(not(feature = "runtime-css"))]
        let line_height_cyclic = false;
        #[cfg(feature = "runtime-css")]
        let mut lh_cyclic_key: Option<CascadeKey> = None;
        #[cfg(not(feature = "runtime-css"))]
        let lh_cyclic_key: Option<CascadeKey> = None;
        #[cfg(feature = "runtime-css")]
        if (custom_state.has_deferred_cycle_targets(false) || !cyclic_shorthand_keys.is_empty())
            && let Some((raw_lh, wrappers, lh_key, lh_win_key)) = winning_candidate_var_raw(
                cands,
                StandardProperty::LineHeight,
                &custom_state,
                facts,
                resolved_dir,
                env,
            )?
        {
            if lh_key.is_some_and(|k| cyclic_shorthand_keys.contains(&k)) {
                line_height_cyclic = true;
                lh_cyclic_key = Some(lh_win_key);
            } else if custom_state.detect_and_break_deferred_cycle(
                &raw_lh,
                &wrappers,
                false,
                &post_fs_calc_ctx,
                &color_ctx_post_fs,
            )? {
                line_height_cyclic = true;
                lh_cyclic_key = Some(lh_win_key);
                if let Some(key) = lh_key {
                    cyclic_shorthand_keys.insert(key);
                }
            }
        }
        if line_height_cyclic {
            style.text.line_height = inherited.line_height;
            style.set_line_height_exact(inherited.line_height_exact());
            let non_default = cands
                .iter()
                .find(|c| Some(c.key) == lh_cyclic_key)
                .is_none_or(|c| !c.from_default_sheet);
            tracker.record(
                StandardProperty::LineHeight,
                SlotEvalOutcome::new(true, non_default, false),
            );
            #[cfg(any(test, feature = "cssom-trace"))]
            if record_trace {
                let mut matched: Vec<String> =
                    cands.iter().filter_map(|c| c.label.clone()).collect();
                matched.sort();
                matched.dedup();
                prop_traces.insert(
                    "line-height".to_owned(),
                    PropertyTrace {
                        value: format_computed_property_default(
                            StandardProperty::LineHeight,
                            &style,
                            None,
                        ),
                        winner: None,
                        matched,
                        invalid_at_computed_value_time: true,
                    },
                );
            }
        } else {
            let outcome = eval_physical_slot(
                StandardProperty::LineHeight,
                cands,
                &mut style,
                &custom_state,
                &line_height_ctx,
                &color_ctx_for_lh,
                facts,
                inherited,
                parent_style,
                env,
                resolved_dir,
                &cyclic_shorthand_keys,
                &mut pending_shorthand_cache,
                &mut exact_colors,
                &mut current_color_props,
                &mut prop_traces,
                record_trace,
            )?;
            tracker.record(StandardProperty::LineHeight, outcome);
        }
    }
    let elem_lh_px = style.resolved_line_height_px();
    let prop_root_lh_explicit = tracker.explicit.contains(StandardProperty::LineHeight);
    if facts.is_root() && (prop_root_fs_explicit || prop_root_lh_explicit) {
        let prop_root_lh_px = computed_line_height_px(
            style.text.line_height,
            style.line_height_exact(),
            style.text.font_size.to_f64_px(),
        );
        style.prop_state_mut().root_line_height_px = Some(MathF64::from_f64(prop_root_lh_px));
    }
    let final_root_lh_px = style
        .prop_state()
        .and_then(|p| p.root_line_height_px)
        .map_or(initial_root_lh_px, MathF64::to_f64);

    // 阶段 5c：用当前元素最终 `font-size` 与 `line-height` 完成含 `lh` 的延迟已注册 `@property` 绝对化。
    let elem_calc_ctx = CalcContext {
        root_font_size_px: final_root_fs_px,
        elem_font_size_px: eval_elem_fs_px,
        root_line_height_px: final_root_lh_px,
        elem_line_height_px: elem_lh_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_w_px),
        container_height_px: Some(cq_h_px),
        cq_w_is_viewport_fallback: cq_w_fallback,
        cq_h_is_viewport_fallback: cq_h_fallback,
        track_viewport_use: true,
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let color_ctx_self_color = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: elem_calc_ctx,
    };
    #[cfg(feature = "runtime-css")]
    custom_state.finalize_lh_typed(&elem_calc_ctx, &color_ctx_self_color)?;
    #[cfg(not(feature = "runtime-css"))]
    let _ = &color_ctx_self_color;

    // 阶段 6a：求值 `color`（`forced-color-adjust` 已在阶段 5a 定稿；`none` 继承父级未强制色，
    // `preserve-parent-color` 继承父级已强制色；自身 `currentColor` 及 `color: inherit|unset` 取父级计算色，
    // 而根元素无作者胜出声明（含 `revert`/`revert-layer`）时默认取当前 `color-scheme` 的 `CanvasText`）。
    let parent_color_for_self_eval = if env.forced_colors == ForcedColorsPref::Active
        && style.props.forced_color_adjust == ForcedColorAdjust::None
        && let Some(&(uc, ref ucss, usys, uexact)) = inherited.unforced_color()
    {
        style.text.color = uc;
        style.set_color_css(ucss.clone());
        style.set_color_system(usys);
        style.set_color_exact(uexact);
        evaluated_color_from_parts(
            uc,
            ucss.as_deref(),
            usys,
            uexact,
            inherited,
            env,
            used_color_scheme,
        )
    } else {
        parent_eval_color
    };
    let default_color_when_unmatched =
        if is_default_root_color_context(facts, inherited, parent_style, env) {
            let root_c =
                env.initial_text_color(style.props.color_scheme.as_deref(), effective_palette);
            style.text.color = root_c;
            EvaluatedColor::from_rgba8(root_c)
        } else {
            parent_color_for_self_eval
        };
    let color_ctx_for_color = ColorEvalCtx {
        current_color: parent_color_for_self_eval,
        system_colors: effective_palette,
        used_color_scheme,
        calc: elem_calc_ctx,
    };
    if let Some(cands) = physical_slots.get(StandardProperty::Color) {
        let outcome = eval_physical_slot(
            StandardProperty::Color,
            cands,
            &mut style,
            &custom_state,
            &elem_calc_ctx,
            &color_ctx_for_color,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &cyclic_shorthand_keys,
            &mut pending_shorthand_cache,
            &mut exact_colors,
            &mut current_color_props,
            &mut prop_traces,
            record_trace,
        )?;
        tracker.record(StandardProperty::Color, outcome);
    }
    let color_inherited_from_parent = !exact_colors.contains_key(&StandardProperty::Color)
        || current_color_props.contains(&StandardProperty::Color);
    let resolved_color = exact_colors
        .get(&StandardProperty::Color)
        .copied()
        .unwrap_or(default_color_when_unmatched);
    if !is_current && resolved_color.needs_exact_css_text() {
        style.set_color_css(Some(Arc::from(resolved_color.to_css_string().as_str())));
    } else {
        style.set_color_css(None);
    }
    style.set_color_system(resolved_color.system_kind());
    if !is_current || resolved_color.needs_exact_css_text() {
        style.set_color_exact(Some(resolved_color.to_exact()));
    } else {
        style.set_color_exact(None);
    }

    apply_default_current_color_slots(&mut style, resolved_color, is_current);

    let color_ctx = ColorEvalCtx {
        current_color: resolved_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: elem_calc_ctx,
    };

    // 阶段 6a½：对从父级自动继承的符号 `currentColor` 属性按本元素最终 `color` 重新求值，
    // 确保 `text-shadow`/`caret-color`/`accent-color`/`fill`/`stroke`/`scrollbar-color`/`list-style-image`
    // 等继承属性在后代覆盖 `color` 后解析至后代自身前景色并继续向更深后代传播。
    if let Some(cc_map) = inherited.inherited_current_color_exprs() {
        for (&prop, expr) in cc_map.as_ref() {
            reapply_current_color_expr(
                prop,
                expr,
                &mut style,
                &color_ctx,
                env,
                &mut exact_colors,
                &mut current_color_props,
            );
        }
    }

    // 阶段 6b：按确定性属性枚举顺序求值其余所有物理长手。
    for &prop in &physical_slots.touched {
        if matches!(
            prop,
            StandardProperty::ColorScheme
                | StandardProperty::FontSize
                | StandardProperty::LineHeight
                | StandardProperty::ForcedColorAdjust
                | StandardProperty::Color
        ) {
            continue;
        }
        let cands = &physical_slots.slots[prop as usize];
        let outcome = eval_physical_slot(
            prop,
            cands,
            &mut style,
            &custom_state,
            &elem_calc_ctx,
            &color_ctx,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &cyclic_shorthand_keys,
            &mut pending_shorthand_cache,
            &mut exact_colors,
            &mut current_color_props,
            &mut prop_traces,
            record_trace,
        )?;
        tracker.record(prop, outcome);
    }

    // 阶段 7：Used-value / 跨属性计算值修正（`border-style: none|hidden` 边框宽度归零、`overflow` 配对规范化、`animation-duration: auto` 时间线收敛、`content` 伪元素规范化 + `forced-colors` 强制系统色）。
    apply_border_style_width_zeroing(&mut style, &mut prop_traces, record_trace);
    apply_overflow_normalization(&mut style, &mut prop_traces, record_trace);
    #[cfg(any(test, feature = "cssom-trace"))]
    if !is_current {
        apply_animation_duration_resolution(&mut style, &mut prop_traces, record_trace);
    }
    super::resolve_reset::apply_content_normalization(
        &mut style,
        facts.pseudo_element,
        &mut prop_traces,
        record_trace,
    );
    apply_forced_colors(
        &mut style,
        inherited,
        color_inherited_from_parent,
        env,
        &mut exact_colors,
        &current_color_props,
        &mut prop_traces,
        record_trace,
    );
    #[cfg(any(test, feature = "cssom-trace"))]
    if !is_current {
        apply_layer_list_normalization(&mut style, &mut prop_traces, record_trace)?;
    } else {
        if style.paint.bg_layers.is_some() {
            let bg_count = style
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.images.as_deref())
                .map_or(1, |imgs| imgs.len().max(1));
            normalize_typed_bg_layers(&mut style, bg_count);
        }
        if style.mask_layers().is_some() {
            let mask_count = style
                .mask_layers()
                .and_then(|m| m.images.as_deref())
                .map_or(1, |imgs| imgs.len().max(1));
            super::computed_mask::normalize_typed_mask_layers(&mut style, mask_count);
        }
    }
    #[cfg(not(any(test, feature = "cssom-trace")))]
    {
        if style.paint.bg_layers.is_some() {
            let bg_count = style
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.images.as_deref())
                .map_or(1, |imgs| imgs.len().max(1));
            normalize_typed_bg_layers(&mut style, bg_count);
        }
        if style.mask_layers().is_some() {
            let mask_count = style
                .mask_layers()
                .and_then(|m| m.images.as_deref())
                .map_or(1, |imgs| imgs.len().max(1));
            super::computed_mask::normalize_typed_mask_layers(&mut style, mask_count);
        }
    }
    canonicalize_sparse_blocks(&mut style);

    let container_type_explicit = physical_slots.contains_key(StandardProperty::ContainerType);
    let container_name_explicit = physical_slots.contains_key(StandardProperty::ContainerName);
    // 写入自定义属性槽位与追踪表
    custom_state.commit_into_style(&mut style, &mut prop_traces, record_trace);
    style.finalize_propagation_state(
        facts,
        inherited,
        outer_cq_w,
        outer_cq_h,
        container_type_explicit,
        container_name_explicit,
        tracker.written.inherited_only(),
        is_current,
    );

    Ok(CoreResolveResult {
        trace: ResolveTrace {
            style,
            matched_specificity,
            properties: prop_traces,
        },
        written: tracker.written,
        written_explicit: tracker.explicit,
        written_non_default: tracker.non_default,
        inherited_forwarded: tracker.copied_from_parent,
        read_parent_non_inherited: tracker.read_parent_non_inherited,
        viewport_used: super::viewport_deps::ViewportUseFlags::NONE,
    })
}

/// 判定当前节点是否处于未覆写默认根色的根节点 `color` 上下文（用于根默认 `color` 与 `:root { color-scheme: dark }`）。
fn is_default_root_color_context(
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
) -> bool {
    facts.is_root()
        && !inherited.from_parent
        && parent_style.is_none()
        && inherited.color == env.default_root_color.unwrap_or(ColorRgba::BLACK)
        && inherited.color_css().is_none()
        && inherited.color_system().is_none()
        && inherited.color_exact().is_none()
}

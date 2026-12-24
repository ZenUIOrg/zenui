//! 动态 `class={expr}`、静态/动态 `style:*` 级联通道与 `StyleSet` 挂载辅助。
//!
//! 本模块隔离了 runtime 对 `zenui-tailwind` 的唯一前端调用点，保证：
//! - 动态 `class` 的每个规范化排序 token 集合仅编译一次（线程内有界缓存 + 全局
//!   `Sheet::try_intern_lowered_class_with` 驻留共享）；
//! - 未知/未在 `css!` 作用域表声明的 token 全量收集进 `StyleMountError::UnknownClasses`，
//!   绝不 panic、不污染缓存，刷新期保留上一次已提交的 `StyleSet`；
//! - 静态 `style:*` 进入 `ComposeInput::inline`（纯静态 inline 不再退回 `StyleSet::EMPTY`），
//!   响应式 `style:*` 经 `supports_typed_inline_decl` 过滤后直连落盘为 `SnapshotElementExtras.inline_decls`，
//!   永不消耗有界的 65,536 `StyleSet` 驻留池。

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::convert::Infallible;

use zenui_presentation::{SnapshotAttr, SnapshotSemantics, SnapshotValue};
use zenui_style::cascade::{
    CapabilityMatrix, Compose, ComposeInput, DeclInternError, Environment, Facts, Inherited,
    InlineDecl, NodeFacts, OverflowVal, PropertyId, Resolve, ResolveInput, Sheet, SheetParseError,
    SheetRef, StandardProperty, StyleSet, StyleSetInternError, ThemeGeneration,
};
use zenui_tailwind::is_builtin_marker_class;
use zenui_tailwind::lower::LowerError;
use zenui_tailwind::utility::DesignSystem;
use zenui_view::{CssInlineStyle, CssStyleValue, PartInline, Read, StyleMountError};

use super::*;

/// 线程局部动态 class 编译缓存的条目上限，避免异常动态输入导致内存无界增长。
const MAX_RUNTIME_CLASS_CACHE_ENTRIES: usize = 4_096;

/// 单次动态 `class={expr}` 求值允许的最大字节数与 token 数，防止畸形输入在切分阶段触发超大分配。
const MAX_DYNAMIC_CLASS_BYTES: usize = 65_536;
const MAX_DYNAMIC_CLASS_TOKENS: usize = 4_096;

/// 单条动态 `class={expr}` 绑定的运行时状态。
#[derive(Clone, Debug)]
pub(crate) struct DynamicClassEntry {
    pub(crate) binding: BindingRef,
    pub(crate) caller_insert_idx: usize,
    pub(crate) sheet: Option<SheetRef>,
}

/// 带动态 `class={expr}` 绑定的元素在 runtime 中的稀疏状态。
#[derive(Clone, Debug)]
pub(crate) struct DynamicClassState {
    pub(crate) base_compose: ComposeInput,
    pub(crate) entries: Vec<DynamicClassEntry>,
}

/// 动态 `style:<prop>` 绑定的底层槽位类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CssStyleKind {
    Text,
    Length,
    Color,
    Opacity,
}

/// 单条动态 CSS `style:<prop>` / `style:--<var>` 或动态后置静态内联声明的运行时状态。
#[derive(Clone, Debug)]
pub(crate) struct MountedCssStyle {
    pub(crate) property: &'static str,
    pub(crate) binding: Option<BindingRef>,
    pub(crate) kind: CssStyleKind,
    pub(crate) decls: Vec<InlineDecl>,
}

/// 挂载期从内联样式序列中切分出的运行期种子条目。
pub(crate) enum MountedCssStyleSeed {
    /// 需要建立响应式绑定槽的动态 `style:<prop>` / `style:--<var>`。
    Dynamic {
        item: CssInlineStyle,
        kind: CssStyleKind,
    },
    /// 排在某条动态前置部件内联之后的静态内联声明（如元素自身 `style="..."`），
    /// 以无绑定静态段保留严格源序，确保调用方静态内联仍优先于部件动态 `css_style`。
    Static(Vec<InlineDecl>),
}

const MAX_INLINE_DECL_CACHE_ENTRIES: usize = 1024;
const MAX_INLINE_DECL_CACHE_PROP_BYTES: usize = 64;
const MAX_INLINE_DECL_CACHE_VAL_BYTES: usize = 128;

#[derive(Default)]
struct InlineDeclCache {
    by_prop: HashMap<Box<str>, HashMap<Box<str>, Vec<InlineDecl>>>,
    total_entries: usize,
}

thread_local! {
    static INLINE_DECL_CACHE: RefCell<InlineDeclCache> = RefCell::new(InlineDeclCache::default());
}

/// 将单条 CSS `property: value` 文本解析为级联 [`InlineDecl`]（空值表示移除/不发射）。
///
/// 通过 [`InlineDecl::parse_single_property`] 拒绝顶层 `;` 声明偷渡，确保单个属性通道
/// 只能发射该属性自身对应的声明；成功解析的短声明在线程内有界复用，免去重复词法/语法解析。
pub(crate) fn parse_css_inline_value(
    property: &str,
    value: &str,
) -> Result<Vec<InlineDecl>, StyleMountError> {
    let cacheable = property.len() <= MAX_INLINE_DECL_CACHE_PROP_BYTES
        && value.len() <= MAX_INLINE_DECL_CACHE_VAL_BYTES;
    if cacheable
        && let Some(hit) = INLINE_DECL_CACHE.with(|cache| {
            cache
                .borrow()
                .by_prop
                .get(property)
                .and_then(|vals| vals.get(value))
                .cloned()
        })
    {
        return Ok(hit);
    }
    let parsed = InlineDecl::parse_single_property(property, value, CapabilityMatrix::CURRENT)
        .map_err(sheet_parse_error_to_style_error)?;
    if cacheable {
        INLINE_DECL_CACHE.with(|cache| {
            let mut guard = cache.borrow_mut();
            if guard.total_entries < MAX_INLINE_DECL_CACHE_ENTRIES {
                let inner = guard.by_prop.entry(property.into()).or_default();
                if inner.insert(value.into(), parsed.clone()).is_none() {
                    guard.total_entries += 1;
                }
            }
        });
    }
    Ok(parsed)
}

/// 已延后到动态内联序列（`seeds`）中的前置声明属性屏障。
///
/// 后续静态声明只有在与全部已延后屏障（包括动态声明与此前因重叠而延后的静态声明）
/// 均不重叠时，才能安全提前折叠进 `StyleSet` 的静态 `compose.inline` 槽；
/// 否则必须保留在 `seeds` 中并登记为新屏障，防止传递性重排破坏 CSS 源序。
#[derive(Clone, Copy)]
enum DeferredProp {
    Known(PropertyId),
    UninternedCustom(&'static str),
    UnknownStandard,
}

impl DeferredProp {
    fn from_css_name(name: &'static str) -> Self {
        if let Some(id) = PropertyId::lookup_existing(name) {
            Self::Known(id)
        } else if PropertyId::is_valid_custom_name(name) {
            Self::UninternedCustom(name)
        } else {
            Self::UnknownStandard
        }
    }

    fn may_overlap(self, prop: PropertyId) -> bool {
        match self {
            Self::Known(id) => id.may_overlap(prop),
            Self::UninternedCustom(name) => prop.is_custom() && prop.css_name() == name,
            Self::UnknownStandard => true,
        }
    }
}

/// 按严格级联源序（`part_inlines` < 元素静态 `compose.inline` < 元素 `css_styles` < `override_inlines`）
/// 折叠静态项进 `compose.inline`，并返回需要保留在动态内联列表中的条目。
pub(crate) fn split_and_fold_inline_styles(
    part_inlines: Vec<PartInline>,
    compose: &mut ComposeInput,
    css_styles: Vec<CssInlineStyle>,
    override_inlines: Vec<PartInline>,
) -> Result<Vec<MountedCssStyleSeed>, StyleMountError> {
    if part_inlines.is_empty() && css_styles.is_empty() && override_inlines.is_empty() {
        return Ok(Vec::new());
    }
    let element_static_inline = compose.take_inline();
    let mut leading_static: Vec<InlineDecl> = Vec::with_capacity(element_static_inline.len());
    let mut seeds: Vec<MountedCssStyleSeed> = Vec::new();
    let mut deferred_props: Vec<DeferredProp> = Vec::new();

    let push_static_decls = |decls: Vec<InlineDecl>,
                             deferred_props: &mut Vec<DeferredProp>,
                             leading_static: &mut Vec<InlineDecl>,
                             seeds: &mut Vec<MountedCssStyleSeed>| {
        for decl in decls {
            let prop = decl.decl().property;
            let overlaps = deferred_props
                .iter()
                .any(|barrier| barrier.may_overlap(prop));
            if !overlaps {
                leading_static.push(decl);
            } else {
                deferred_props.push(DeferredProp::Known(prop));
                if let Some(MountedCssStyleSeed::Static(last)) = seeds.last_mut() {
                    last.push(decl);
                } else {
                    seeds.push(MountedCssStyleSeed::Static(vec![decl]));
                }
            }
        }
    };

    let process_css_style = |item: CssInlineStyle,
                             deferred_props: &mut Vec<DeferredProp>,
                             leading_static: &mut Vec<InlineDecl>,
                             seeds: &mut Vec<MountedCssStyleSeed>|
     -> Result<(), StyleMountError> {
        match &item.value {
            CssStyleValue::Text(Read::Static(text)) => {
                let decls = parse_css_inline_value(item.property, text)?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Text(Read::Once(once)) => {
                let text = once.clone().into_inner();
                let decls = parse_css_inline_value(item.property, &text)?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Text(Read::Dynamic(_)) => {
                // 动态源不在挂载期提前 `read_once`：由紧随其后的值阶段绑定刷新求值一次，
                // 避免双次求值及在回滚的拟议 `For`/`Show` 分支里泄漏 memo 计算。
                deferred_props.push(DeferredProp::from_css_name(item.property));
                seeds.push(MountedCssStyleSeed::Dynamic {
                    item,
                    kind: CssStyleKind::Text,
                });
            }
            CssStyleValue::Length(Read::Static(v)) => {
                let decls = parse_css_inline_value(item.property, &v.to_css_value())?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Length(Read::Once(once)) => {
                let v = once.clone().into_inner();
                let decls = parse_css_inline_value(item.property, &v.to_css_value())?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Length(Read::Dynamic(_)) => {
                deferred_props.push(DeferredProp::from_css_name(item.property));
                seeds.push(MountedCssStyleSeed::Dynamic {
                    item,
                    kind: CssStyleKind::Length,
                });
            }
            CssStyleValue::Color(Read::Static(v)) => {
                let decls = parse_css_inline_value(item.property, &v.to_css_value())?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Color(Read::Once(once)) => {
                let v = once.clone().into_inner();
                let decls = parse_css_inline_value(item.property, &v.to_css_value())?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Color(Read::Dynamic(_)) => {
                deferred_props.push(DeferredProp::from_css_name(item.property));
                seeds.push(MountedCssStyleSeed::Dynamic {
                    item,
                    kind: CssStyleKind::Color,
                });
            }
            CssStyleValue::Opacity(Read::Static(v)) => {
                let decls = parse_css_inline_value(item.property, &v.to_css_value())?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Opacity(Read::Once(once)) => {
                let v = once.clone().into_inner();
                let decls = parse_css_inline_value(item.property, &v.to_css_value())?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Opacity(Read::Dynamic(_)) => {
                deferred_props.push(DeferredProp::from_css_name(item.property));
                seeds.push(MountedCssStyleSeed::Dynamic {
                    item,
                    kind: CssStyleKind::Opacity,
                });
            }
        }
        Ok(())
    };

    for part_item in part_inlines {
        match part_item {
            PartInline::Decl(decl) => {
                push_static_decls(
                    vec![decl],
                    &mut deferred_props,
                    &mut leading_static,
                    &mut seeds,
                );
            }
            PartInline::Css(item) => {
                process_css_style(item, &mut deferred_props, &mut leading_static, &mut seeds)?;
            }
        }
    }
    push_static_decls(
        element_static_inline,
        &mut deferred_props,
        &mut leading_static,
        &mut seeds,
    );
    let mut deduped_css: Vec<CssInlineStyle> = Vec::with_capacity(css_styles.len());
    for item in css_styles {
        if let Some(pos) = deduped_css.iter().position(|e| e.property == item.property) {
            deduped_css.remove(pos);
        }
        deduped_css.push(item);
    }
    for item in deduped_css {
        process_css_style(item, &mut deferred_props, &mut leading_static, &mut seeds)?;
    }
    for override_item in override_inlines {
        match override_item {
            PartInline::Decl(decl) => {
                push_static_decls(
                    vec![decl],
                    &mut deferred_props,
                    &mut leading_static,
                    &mut seeds,
                );
            }
            PartInline::Css(item) => {
                process_css_style(item, &mut deferred_props, &mut leading_static, &mut seeds)?;
            }
        }
    }

    for decl in leading_static {
        compose.push_inline(decl);
    }
    Ok(seeds)
}

#[derive(Clone)]
struct CachedClassCompilation {
    sheet: &'static Sheet,
    unknown: Vec<String>,
}

struct RuntimeClassCache {
    ds: DesignSystem,
    entries: HashMap<Vec<String>, CachedClassCompilation>,
}

impl RuntimeClassCache {
    fn new() -> Self {
        Self {
            ds: DesignSystem::zenui(),
            entries: HashMap::new(),
        }
    }

    fn compile_or_get(
        &mut self,
        canonical_tokens: &[String],
        raw_tokens: &[&str],
        is_allowed_unknown: impl Fn(&str) -> bool,
    ) -> Result<CachedClassCompilation, StyleMountError> {
        if let Some(hit) = self.entries.get(canonical_tokens) {
            // 缓存命中时仍按当前元素的 `base_compose.scopes()` 实时校验未知 hook，
            // 防止跨组件串味；失败时不修改缓存。
            if !hit.unknown.is_empty() {
                let bad = collect_disallowed_unknown(raw_tokens, &hit.unknown, &is_allowed_unknown);
                if !bad.is_empty() {
                    return Err(StyleMountError::UnknownClasses { tokens: bad });
                }
            }
            return Ok(hit.clone());
        }
        let refs: Vec<&str> = canonical_tokens.iter().map(String::as_str).collect();
        // 先于任何全局属性/值/class 表驻留校验未识别 token，确保非法动态 class 零池污染。
        let lowered = match self
            .ds
            .lower_candidates_with_defaults_validated(
                &refs,
                CapabilityMatrix::CURRENT,
                &is_allowed_unknown,
            )
            .map_err(|err| match err {
                LowerError::Capability(cap) => StyleMountError::Capability {
                    target: cap.target.clone(),
                    message: cap.to_string(),
                },
                LowerError::Parse(parse) => StyleMountError::Parse(parse.to_string()),
                other => StyleMountError::Parse(other.to_string()),
            })? {
            Ok(lowered) => lowered,
            Err(disallowed) => {
                let bad = collect_disallowed_unknown(raw_tokens, &disallowed, &is_allowed_unknown);
                return Err(StyleMountError::UnknownClasses { tokens: bad });
            }
        };
        let sheet =
            Sheet::try_intern_lowered_class_with(&refs, || Ok::<_, Infallible>(lowered.sheet))
                .expect("infallible closure")
                .map_err(|_| {
                    StyleMountError::Capacity(
                        "class token sheet interner reached its capacity limit",
                    )
                })?;
        let compiled = CachedClassCompilation {
            sheet,
            unknown: lowered.unknown,
        };
        if self.entries.len() < MAX_RUNTIME_CLASS_CACHE_ENTRIES {
            self.entries
                .insert(canonical_tokens.to_vec(), compiled.clone());
        }
        Ok(compiled)
    }
}

fn collect_disallowed_unknown(
    raw_tokens: &[&str],
    unknown_list: &[String],
    is_allowed_unknown: &impl Fn(&str) -> bool,
) -> Vec<String> {
    let unknown_set: BTreeSet<&str> = unknown_list.iter().map(String::as_str).collect();
    let mut seen = BTreeSet::new();
    let mut bad = Vec::new();
    for &tok in raw_tokens {
        if !unknown_set.contains(tok) || !seen.insert(tok) {
            continue;
        }
        if !is_allowed_unknown(tok) {
            bad.push(tok.to_owned());
        }
    }
    bad
}

thread_local! {
    static CLASS_CACHE: RefCell<RuntimeClassCache> = RefCell::new(RuntimeClassCache::new());
}

/// 将 `StyleSetInternError` 归一为结构化 [`StyleMountError`]。
pub(crate) fn intern_error_to_style_error(err: StyleSetInternError) -> StyleMountError {
    match err {
        StyleSetInternError::ClassSheetCapacity { .. } => {
            StyleMountError::Capacity("class token sheet interner reached its capacity limit")
        }
        _ => StyleMountError::Capacity("style set registry reached its capacity limit"),
    }
}

/// 将静态 `style="..."` 懒解析错误归一为结构化 [`StyleMountError`]。
pub(crate) fn sheet_parse_error_to_style_error(err: SheetParseError) -> StyleMountError {
    match err {
        SheetParseError::Capability(cap) => StyleMountError::Capability {
            target: cap.target.clone(),
            message: cap.to_string(),
        },
        SheetParseError::Intern(
            DeclInternError::PropertyCapacity { .. } | DeclInternError::ValueCapacity,
        ) => StyleMountError::Capacity("style property or value pool reached its capacity limit"),
        other => StyleMountError::Parse(other.to_string()),
    }
}

/// 解析并校验单条动态 `class` 文本，产出可插入 `utilities` 原点的 [`SheetRef`]（空串返回 `Ok(None)`）。
pub(crate) fn compile_dynamic_class_sheet(
    raw: &str,
    base_compose: &ComposeInput,
) -> Result<Option<SheetRef>, StyleMountError> {
    if raw.len() > MAX_DYNAMIC_CLASS_BYTES {
        return Err(StyleMountError::Capacity(
            "dynamic class string exceeded byte budget",
        ));
    }
    let mut raw_tokens = Vec::new();
    for tok in raw.split_whitespace() {
        if raw_tokens.len() >= MAX_DYNAMIC_CLASS_TOKENS {
            return Err(StyleMountError::Capacity(
                "dynamic class string exceeded token budget",
            ));
        }
        raw_tokens.push(tok);
    }
    if raw_tokens.is_empty() {
        return Ok(None);
    }

    let canonical: Vec<String> = raw_tokens
        .iter()
        .map(|t| (*t).to_owned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let is_allowed_unknown = |tok: &str| {
        is_builtin_marker_class(tok)
            || base_compose
                .scopes()
                .iter()
                .any(|scope| scope.sheet().declares_hook_runtime(tok))
    };

    let compiled = CLASS_CACHE.with(|cache| {
        cache
            .borrow_mut()
            .compile_or_get(&canonical, &raw_tokens, is_allowed_unknown)
    })?;
    Ok(Some(SheetRef::new(compiled.sheet)))
}

/// 按非递减槽位顺序把多条动态 class 表插入 `base_compose` 并驻留 [`StyleSet`]。
pub(crate) fn compose_with_dynamic_sheets(
    base_compose: &ComposeInput,
    entries: impl IntoIterator<Item = (usize, Option<SheetRef>)>,
) -> Result<StyleSet, StyleMountError> {
    let mut compose = base_compose.clone();
    let mut inserted = 0usize;
    for (idx, sheet) in entries {
        if let Some(sheet) = sheet {
            compose.insert_caller(idx + inserted, sheet);
            inserted += 1;
        }
    }
    Compose::run(compose).map_err(intern_error_to_style_error)
}

/// 解析、校验并合成单条动态 `class` 文本对应的 [`StyleSet`]。
///
/// - 相同 token 集合的不同排列命中同一缓存条目与同一 `&'static Sheet`；
/// - 未知 token 按原始出现顺序去重并全部收集，不在首个错误处截断；
/// - 作用域 hook 按当前元素的 `base_compose.scopes()` 实时校验，跨组件不串味；
/// - 动态 class 表按 `caller_insert_idx` 插入 utilities 原点，确保父级调用方静态 class 保持后胜；
/// - 任何错误都不污染全局或线程内缓存。
#[cfg(test)]
pub(crate) fn compile_dynamic_class_set(
    raw: &str,
    base_compose: &ComposeInput,
    caller_insert_idx: usize,
) -> Result<StyleSet, StyleMountError> {
    let sheet = compile_dynamic_class_sheet(raw, base_compose)?;
    compose_with_dynamic_sheets(base_compose, [(caller_insert_idx, sheet)])
}

/// 收集元素当前帧全部**动态** `style:*` 与 `style:--*` 的级联 [`InlineDecl`]（不进入 `StyleSet` 驻留池）。
pub(crate) fn snapshot_dynamic_inline_decls(state: &State, element: usize) -> Vec<InlineDecl> {
    let dynamic_css = state.element_dynamic_css_styles(element);
    if dynamic_css.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for css in dynamic_css {
        out.extend_from_slice(&css.decls);
    }
    out
}

struct CssStyleRefreshTarget {
    tree: TreeKey,
    id: usize,
    idx: usize,
    property: &'static str,
    binding: BindingRef,
    source: ReadSlot,
}

fn refresh_css_style_typed<T: crate::node::BindingValue + PartialEq + 'static>(
    target: CssStyleRefreshTarget,
    to_css: impl FnOnce(&T) -> String,
    any_changed: &mut bool,
    any_fault: &mut bool,
) {
    let CssStyleRefreshTarget {
        tree,
        id,
        idx,
        property,
        binding,
        source,
    } = target;
    let committed = with_state(|state| {
        state
            .nodes
            .binding_table(tree)
            .and_then(|table| table.slot::<T>(binding))
            .and_then(|slot| slot.current.clone())
    });
    let next = source.evaluate::<T>();
    with_state(|state| {
        state.binding_evaluations = state.binding_evaluations.saturating_add(1);
        match next {
            ReadValue::Value(next_val) => {
                if let Some(epoch) = source.change_epoch(state) {
                    state
                        .nodes
                        .binding_table_mut(tree)
                        .record_epoch(binding, epoch);
                }
                if committed.as_ref() == Some(&next_val) {
                    if let Some(slot) = state.nodes.binding_table_mut(tree).slot_mut::<T>(binding) {
                        slot.fault = None;
                    }
                    return;
                }
                let css_text = to_css(&next_val);
                match parse_css_inline_value(property, &css_text) {
                    Ok(decls) => {
                        if let Some(slot) =
                            state.nodes.binding_table_mut(tree).slot_mut::<T>(binding)
                        {
                            slot.current = Some(next_val);
                            slot.fault = None;
                        }
                        if let Some(list) = state.dynamic_css_styles.get_mut(&id)
                            && let Some(entry) = list.get_mut(idx)
                            && entry.decls != decls
                        {
                            entry.decls = decls;
                            *any_changed = true;
                        }
                    }
                    Err(error) => {
                        if let Some(slot) =
                            state.nodes.binding_table_mut(tree).slot_mut::<T>(binding)
                        {
                            slot.fault = None;
                        }
                        if let Some(element_id) = state.elements.get(id).map(|el| el.id) {
                            state.push_diagnostic(RuntimeDiagnostic::StyleUpdateFailed {
                                node: element_id,
                                error,
                            });
                        }
                    }
                }
            }
            ReadValue::Fault(fault) => {
                if let Some(slot) = state.nodes.binding_table_mut(tree).slot_mut::<T>(binding) {
                    slot.fault = Some(fault.clone());
                }
                if committed.is_none()
                    && let Some(list) = state.dynamic_css_styles.get_mut(&id)
                    && let Some(entry) = list.get_mut(idx)
                    && !entry.decls.is_empty()
                {
                    entry.decls.clear();
                    *any_changed = true;
                }
                state.record_read_fault(fault);
                *any_fault = true;
            }
        }
    });
}

/// 刷新单个元素的动态 `style:<prop>` / `style:--<var>` 绑定；返回是否有变更及是否出现读取 fault。
pub(crate) fn refresh_element_dynamic_css_styles(
    tree: TreeKey,
    _node: NodeRef,
    id: usize,
) -> (bool, bool) {
    let plans = with_state(|state| {
        let styles = state.element_dynamic_css_styles(id);
        if styles.is_empty() {
            return Vec::new();
        }
        let Some(table) = state.nodes.binding_table(tree) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (idx, item) in styles.iter().enumerate() {
            let Some(binding) = item.binding else {
                continue;
            };
            let Some(source) = table.read_slot(binding) else {
                continue;
            };
            if source.is_static() {
                continue;
            }
            let should_eval = source.is_disposed(state)
                || table.has_fault(binding)
                || table.last_epoch(binding) != source.change_epoch(state)
                || source.is_dirty(state);
            if !should_eval {
                continue;
            }
            out.push((idx, item.property, binding, item.kind, source));
        }
        out
    });
    if plans.is_empty() {
        return (false, false);
    }
    let mut any_changed = false;
    let mut any_fault = false;
    for (idx, property, binding, kind, source) in plans {
        let target = CssStyleRefreshTarget {
            tree,
            id,
            idx,
            property,
            binding,
            source,
        };
        match kind {
            CssStyleKind::Text => refresh_css_style_typed::<String>(
                target,
                Clone::clone,
                &mut any_changed,
                &mut any_fault,
            ),
            CssStyleKind::Length => refresh_css_style_typed::<zenui_style::Length>(
                target,
                |v| v.to_css_value(),
                &mut any_changed,
                &mut any_fault,
            ),
            CssStyleKind::Color => refresh_css_style_typed::<zenui_style::Color>(
                target,
                |v| v.to_css_value(),
                &mut any_changed,
                &mut any_fault,
            ),
            CssStyleKind::Opacity => refresh_css_style_typed::<zenui_style::Opacity>(
                target,
                |v| v.to_css_value(),
                &mut any_changed,
                &mut any_fault,
            ),
        }
    }
    (any_changed, any_fault)
}

fn build_runtime_element_node_facts(
    tag: &str,
    attrs: &[SnapshotAttr],
    semantics: &SnapshotSemantics,
    disabled: bool,
    style_set: StyleSet,
) -> NodeFacts {
    let mut node = NodeFacts::new(tag);
    let tokens: Vec<&'static str> = style_set.with_parts(|parts| {
        parts
            .base()
            .iter()
            .chain(parts.components())
            .chain(parts.utilities())
            .filter_map(|sheet_ref| sheet_ref.sheet().tokens())
            .flat_map(|slice| slice.iter().copied())
            .collect()
    });
    for tok in tokens {
        node = node.with_class(tok);
    }
    for attr in attrs {
        match attr.value() {
            SnapshotValue::Text(text) => {
                if attr.name() == "id" {
                    node = node.with_id(text.as_str());
                }
                node = node.with_attr(attr.name(), text.as_str());
            }
            SnapshotValue::Bool(true) => {
                node = node.with_attr(attr.name(), "");
            }
            SnapshotValue::Bool(false) => {}
        }
    }
    let mut saw_open_attr = false;
    let mut saw_data_state = false;
    semantics.for_each_projected_css_attr(disabled, |name, value| {
        if name == "data-open" || name == "data-closed" {
            saw_open_attr = true;
        }
        if name == "data-state" {
            saw_data_state = true;
        }
        node.attrs
            .entry(name.to_owned())
            .or_insert_with(|| value.to_owned());
    });
    if let Some(open) = attrs
        .iter()
        .find(|a| a.name() == "open")
        .and_then(SnapshotAttr::as_bool)
    {
        if !saw_open_attr {
            node.attrs
                .entry(String::from(if open { "data-open" } else { "data-closed" }))
                .or_default();
        }
        if !saw_data_state {
            node.attrs
                .entry(String::from("data-state"))
                .or_insert_with(|| String::from(if open { "open" } else { "closed" }));
        }
    }
    node
}

/// 判定单个运行时元素自身是否实际匹配至少一条兄弟关系选择器（`+`/`~`/`peer-*`/`:has(+)`/`:has(~)`）。
///
/// 先经 O(1) 样式集汇总位快路径剪枝，再按元素静态主体（含投影后的 `role`/`aria-*`/`data-state`）
/// 过滤共享 `css!` 作用域表，确保组件内面向行内部子元素的规则不会误报到窗口化 `For` 直接行根上。
pub(crate) fn element_has_effective_sibling_relation(
    tag: &str,
    attrs: &[SnapshotAttr],
    semantics: &SnapshotSemantics,
    disabled: bool,
    style_set: StyleSet,
) -> bool {
    if !style_set.has_sibling_relation_selectors() {
        return false;
    }
    let node = build_runtime_element_node_facts(tag, attrs, semantics, disabled, style_set);
    style_set
        .try_effective_deps_for_node(&node)
        .is_ok_and(|deps| deps.has_sibling_relation_selectors)
}

/// 解析由级联 `StyleSet` 或动态 `inline_decls` 显式写入的 `(overflow-x, overflow-y)`。
///
/// 仅在对应物理轴出现在 `out.written` 时返回 `Some(...)`，使并存期 `observe.rs` 能用级联
/// `overflow: visible` 覆盖旧 class `overflow-hidden`，同时不破坏未覆盖轴上的旧声明。
pub(crate) fn element_style_set_overflow(
    tag: &str,
    attrs: &[SnapshotAttr],
    semantics: &SnapshotSemantics,
    disabled: bool,
    style_set: StyleSet,
    inline_decls: &[InlineDecl],
) -> (Option<OverflowVal>, Option<OverflowVal>) {
    if !style_set.has_compiled_cascade() && inline_decls.is_empty() {
        return (None, None);
    }
    let node = build_runtime_element_node_facts(tag, attrs, semantics, disabled, style_set);
    let facts = Facts::standalone(node);
    let env = Environment::new();
    let Ok(out) = Resolve::run_with_extra_inline(
        ResolveInput::new(
            style_set,
            &facts,
            &Inherited::default(),
            &env,
            ThemeGeneration::INITIAL,
        ),
        inline_decls,
    ) else {
        return (None, None);
    };
    let ox = out
        .written
        .contains(StandardProperty::OverflowX)
        .then_some(out.style.layout.overflow_x);
    let oy = out
        .written
        .contains(StandardProperty::OverflowY)
        .then_some(out.style.layout.overflow_y);
    (ox, oy)
}

/// 刷新单个元素的全部动态 `class={expr}` 绑定；返回 `StyleSet` 是否发生变化，以及是否出现读取 fault。
pub(crate) fn refresh_element_dynamic_class(
    tree: TreeKey,
    node: NodeRef,
    id: usize,
) -> (bool, bool) {
    let plan = with_state(|state| {
        let dyn_class = state.element_dynamic_class(id)?;
        let table = state.nodes.binding_table(tree)?;
        let mut dirty = Vec::new();
        for (idx, entry) in dyn_class.entries.iter().enumerate() {
            let Some(source) = table.read_slot(entry.binding) else {
                continue;
            };
            if source.is_static() {
                continue;
            }
            let should_eval = source.is_disposed(state)
                || table.has_fault(entry.binding)
                || table.last_epoch(entry.binding) != source.change_epoch(state)
                || source.is_dirty(state);
            if !should_eval {
                continue;
            }
            let committed = table.text_current(entry.binding).map(str::to_owned);
            dirty.push((idx, entry.binding, source, committed));
        }
        if dirty.is_empty() {
            return None;
        }
        let current_slots: Vec<(usize, Option<SheetRef>)> = dyn_class
            .entries
            .iter()
            .map(|e| (e.caller_insert_idx, e.sheet))
            .collect();
        Some((
            dyn_class.base_compose.clone(),
            current_slots,
            dirty,
            state.elements[id].id,
        ))
    });
    let Some((base_compose, mut next_slots, dirty, element_id)) = plan else {
        return (false, false);
    };

    let mut evaluated = Vec::with_capacity(dirty.len());
    for (idx, binding, source, committed) in dirty {
        let next = source.evaluate::<String>();
        evaluated.push((idx, binding, source, committed, next));
    }

    struct PendingClassUpdate {
        idx: usize,
        binding: BindingRef,
        committed: Option<String>,
        next_text: String,
        next_sheet: Option<SheetRef>,
    }

    with_state(|state| {
        let mut any_fault = false;
        let mut pending_updates: Vec<PendingClassUpdate> = Vec::new();
        for (idx, binding, source, committed, next) in evaluated {
            state.binding_evaluations = state.binding_evaluations.saturating_add(1);
            match next {
                ReadValue::Value(next_text) => {
                    if let Some(epoch) = source.change_epoch(state) {
                        state
                            .nodes
                            .binding_table_mut(tree)
                            .record_epoch(binding, epoch);
                    }
                    if committed.as_deref() == Some(next_text.as_str()) {
                        if let Some(slot) = state
                            .nodes
                            .binding_table_mut(tree)
                            .slot_mut::<String>(binding)
                        {
                            slot.fault = None;
                        }
                        continue;
                    }
                    match compile_dynamic_class_sheet(&next_text, &base_compose) {
                        Ok(next_sheet) => {
                            if let Some(slot_pair) = next_slots.get_mut(idx) {
                                slot_pair.1 = next_sheet;
                            }
                            pending_updates.push(PendingClassUpdate {
                                idx,
                                binding,
                                committed,
                                next_text,
                                next_sheet,
                            });
                        }
                        Err(error) => {
                            if let Some(slot) = state
                                .nodes
                                .binding_table_mut(tree)
                                .slot_mut::<String>(binding)
                            {
                                slot.fault = None;
                            }
                            state.push_diagnostic(RuntimeDiagnostic::StyleUpdateFailed {
                                node: element_id,
                                error,
                            });
                        }
                    }
                }
                ReadValue::Fault(fault) => {
                    if let Some(slot) = state
                        .nodes
                        .binding_table_mut(tree)
                        .slot_mut::<String>(binding)
                    {
                        slot.fault = Some(fault.clone());
                    }
                    state.record_read_fault(fault);
                    any_fault = true;
                }
            }
        }
        if pending_updates.is_empty() {
            return (false, any_fault);
        }
        match compose_with_dynamic_sheets(&base_compose, next_slots) {
            Ok(new_style_set) => {
                let old_style_set = state.element_style_set(id);
                for update in pending_updates {
                    if let Some(slot) = state
                        .nodes
                        .binding_table_mut(tree)
                        .slot_mut::<String>(update.binding)
                    {
                        slot.fault = None;
                        slot.current = Some(update.next_text.clone());
                    }
                    if let Some(dyn_state) = state.dynamic_classes.get_mut(&id)
                        && let Some(entry) = dyn_state.entries.get_mut(update.idx)
                    {
                        entry.sheet = update.next_sheet;
                    }
                    state.record_binding_patch(
                        tree,
                        node,
                        BindingPart::Class(update.idx as u16),
                        update.committed,
                        Some(update.next_text),
                        None,
                    );
                }
                state.set_element_style_set(id, new_style_set);
                (old_style_set != new_style_set, any_fault)
            }
            Err(error) => {
                for update in pending_updates {
                    if let Some(slot) = state
                        .nodes
                        .binding_table_mut(tree)
                        .slot_mut::<String>(update.binding)
                    {
                        slot.fault = None;
                    }
                }
                state.push_diagnostic(RuntimeDiagnostic::StyleUpdateFailed {
                    node: element_id,
                    error,
                });
                (false, any_fault)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use zenui_style::Opacity;
    use zenui_style::cascade::{CompiledSheet, InlineDecl, Sheet, StyleSet};
    use zenui_view::{element, on_click0, semantic_label};

    use super::*;
    use crate::{FakeClock, Runtime, once, signal};

    #[test]
    fn static_style_attr_populates_non_empty_style_set_and_dynamic_uses_inline_decls() {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                let opacity = signal(Opacity::percent(50));
                Ok(MountPlan::new(vec![
                    element("view", vec![semantic_label("target")], Vec::new())
                        .with_css_style("width", once(zenui_style::px(120.0)))
                        .with_css_style("opacity", opacity),
                    element(
                        "button",
                        vec![
                            semantic_label("bump"),
                            on_click0(move || opacity.set(Opacity::percent(80))),
                        ],
                        Vec::new(),
                    ),
                ]))
            })
            .expect("mount");

        let snap = runtime.presentation().expect("snapshot");
        let el = snap.find_label("target").expect("target element");
        // 静态 style:width 进入 StyleSet（不再是 StyleSet::EMPTY）。
        assert_ne!(el.style_set(), StyleSet::EMPTY);
        assert!(el.style_set().has_compiled_cascade());
        assert_eq!(el.style_set().parts().inline().len(), 1);
        // 动态 style:opacity 落入 SnapshotElementExtras.inline_decls，不占 StyleSet 池。
        assert_eq!(el.inline_decls().len(), 1);
        let initial_set = el.style_set();
        let initial_inline = el.inline_decls().to_vec();

        let turn = runtime.click_label("bump").expect("click bump");
        assert!(turn.changed());
        let snap2 = runtime.presentation().expect("snapshot 2");
        let el2 = snap2.find_label("target").expect("target element 2");
        assert_eq!(
            el2.style_set(),
            initial_set,
            "reactive style:* must keep StyleSet handle unchanged"
        );
        assert_ne!(el2.inline_decls(), initial_inline.as_slice());
    }

    #[test]
    fn dynamic_class_toggles_caches_permutations_and_retains_last_on_error() {
        static CACHE: OnceLock<CompiledSheet> = OnceLock::new();
        static SCOPE: Sheet = Sheet::scope_css(&["card"], ".card { padding: 8px; }", &CACHE);

        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                let cls = signal("p-4 card".to_owned());
                Ok(MountPlan::new(vec![
                    element("view", vec![semantic_label("box")], Vec::new())
                        .in_scope(&SCOPE)
                        .with_dynamic_class(cls.into()),
                    element(
                        "button",
                        vec![
                            semantic_label("permute"),
                            on_click0(move || cls.set("card p-4".to_owned())),
                        ],
                        Vec::new(),
                    ),
                    element(
                        "button",
                        vec![
                            semantic_label("switch"),
                            on_click0(move || cls.set("p-2 bg-primary".to_owned())),
                        ],
                        Vec::new(),
                    ),
                    element(
                        "button",
                        vec![
                            semantic_label("back"),
                            on_click0(move || cls.set("p-4 card".to_owned())),
                        ],
                        Vec::new(),
                    ),
                    element(
                        "button",
                        vec![
                            semantic_label("bad"),
                            on_click0(move || cls.set("bad-one p-2 bad-two".to_owned())),
                        ],
                        Vec::new(),
                    ),
                ]))
            })
            .expect("mount valid dynamic class");

        let set1 = runtime
            .presentation()
            .expect("snap1")
            .find_label("box")
            .expect("box")
            .style_set();
        assert!(set1.has_compiled_cascade());

        // 同 token 集逆序排列命中同一 StyleSet 句柄，不改变快照内容。
        let rep = runtime.click_label("permute").expect("permute");
        assert!(
            !rep.changed(),
            "permuted identical token set yields same StyleSet"
        );
        let set_perm = runtime
            .presentation()
            .expect("snap")
            .find_label("box")
            .expect("box")
            .style_set();
        assert_eq!(set1, set_perm);

        // 切到另一组合法类。
        let rep = runtime.click_label("switch").expect("switch");
        assert!(rep.changed());
        let set2 = runtime
            .presentation()
            .expect("snap2")
            .find_label("box")
            .expect("box")
            .style_set();
        assert_ne!(set2, set1);

        // 切回初始组合命中缓存并回到精确同一 StyleSet。
        let rep = runtime.click_label("back").expect("back");
        assert!(rep.changed());
        assert_eq!(
            runtime
                .presentation()
                .expect("snap")
                .find_label("box")
                .expect("box")
                .style_set(),
            set1
        );

        // 写入含多个非法 token 的动态 class：保留上次已提交 StyleSet，并在诊断中列出全部非法 token。
        let rep = runtime.click_label("bad").expect("bad");
        assert!(!rep.changed());
        assert_eq!(
            runtime
                .presentation()
                .expect("snap")
                .find_label("box")
                .expect("box")
                .style_set(),
            set1
        );
        let diags = runtime.take_diagnostics();
        assert_eq!(diags.len(), 1);
        match &diags[0] {
            RuntimeDiagnostic::StyleUpdateFailed {
                error: StyleMountError::UnknownClasses { tokens },
                ..
            } => assert_eq!(tokens, &["bad-one", "bad-two"]),
            other => panic!("unexpected diagnostic: {other:?}"),
        }
    }

    #[test]
    fn dynamic_class_mount_rejects_unknown_tokens_with_full_list_without_panic() {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let err = runtime
            .mount(move || {
                let cls = signal("ghost-a p-4 ghost-b".to_owned());
                Ok(MountPlan::new(vec![
                    element("view", Vec::new(), Vec::new()).with_dynamic_class(cls.into()),
                ]))
            })
            .expect_err("mount must reject unknown dynamic class tokens");
        assert_eq!(
            err,
            MountError::Style(StyleMountError::UnknownClasses {
                tokens: vec!["ghost-a".to_owned(), "ghost-b".to_owned()]
            })
        );
    }

    #[test]
    fn invalid_dynamic_class_does_not_pollute_thread_or_global_class_pools() {
        static CACHE: OnceLock<CompiledSheet> = OnceLock::new();
        static SCOPE: Sheet =
            Sheet::scope_css(&["card-iso"], ".card-iso { padding: 4px; }", &CACHE);

        let empty = ComposeInput::new();
        let err1 = compile_dynamic_class_set("sentinel-bad-alpha-9182", &empty, 0)
            .expect_err("pure unknown token must fail");
        assert_eq!(
            err1,
            StyleMountError::UnknownClasses {
                tokens: vec!["sentinel-bad-alpha-9182".to_owned()]
            }
        );
        let err2 = compile_dynamic_class_set("p-4 sentinel-bad-beta-9183", &empty, 0)
            .expect_err("mixed valid + unknown token must fail");
        assert_eq!(
            err2,
            StyleMountError::UnknownClasses {
                tokens: vec!["sentinel-bad-beta-9183".to_owned()]
            }
        );

        // 线程内缓存不得写入任何非法条目。
        let canonical1 = vec!["sentinel-bad-alpha-9182".to_owned()];
        let canonical2 = vec!["p-4".to_owned(), "sentinel-bad-beta-9183".to_owned()];
        CLASS_CACHE.with(|cache| {
            let guard = cache.borrow();
            assert!(!guard.entries.contains_key(&canonical1));
            assert!(!guard.entries.contains_key(&canonical2));
        });

        // 全局 LOWERED_CLASS_SHEETS 探针：若未入池，闭包将被执行并返回 Err("miss")（对全局池零写入）。
        let probe1 = Sheet::try_intern_lowered_class_with(&["sentinel-bad-alpha-9182"], || {
            Err::<CompiledSheet, _>("miss")
        });
        assert!(matches!(probe1, Err("miss")));
        let probe2 =
            Sheet::try_intern_lowered_class_with(&["p-4", "sentinel-bad-beta-9183"], || {
                Err::<CompiledSheet, _>("miss")
            });
        assert!(matches!(probe2, Err("miss")));

        // 跨作用域隔离：组件 A 声明 .card-iso 后合法缓存；组件 B 未声明该 hook 时必须拒绝。
        let mut scoped_compose = ComposeInput::new();
        scoped_compose.push_scope(SheetRef::new(&SCOPE));
        let ok_set = compile_dynamic_class_set("card-iso p-4", &scoped_compose, 0)
            .expect("declared hook in scoped component must succeed");
        assert_ne!(ok_set, StyleSet::EMPTY);

        let cross_err = compile_dynamic_class_set("card-iso p-4", &empty, 0)
            .expect_err("undeclared hook must be rejected even after another scope cached it");
        assert_eq!(
            cross_err,
            StyleMountError::UnknownClasses {
                tokens: vec!["card-iso".to_owned()]
            }
        );
    }

    #[test]
    fn raw_inline_decls_enter_style_set_and_trigger_presentation_delta() {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let decls = InlineDecl::parse_css(
            "padding: 12px; color: red !important",
            CapabilityMatrix::CURRENT,
        )
        .expect("parse inline");
        runtime
            .mount(move || {
                Ok(MountPlan::new(vec![
                    element("view", Vec::new(), Vec::new()).with_inline_decls(decls),
                ]))
            })
            .expect("mount");
        let snap = runtime.presentation().expect("snap");
        let el = snap.roots()[0].as_element().expect("el");
        assert_ne!(el.style_set(), StyleSet::EMPTY);
        assert_eq!(el.style_set().parts().inline().len(), 2);
    }

    #[test]
    fn inline_style_cached_error_propagates_to_mount_error_without_panic() {
        static ERR_CACHE: OnceLock<Box<[InlineDecl]>> = OnceLock::new();
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let err = runtime
            .mount(|| {
                let res = InlineDecl::parse_css_cached(
                    &ERR_CACHE,
                    "mask-type: luminance",
                    CapabilityMatrix::CURRENT,
                );
                Ok(MountPlan::new(vec![
                    element("view", Vec::new(), Vec::new()).with_inline_decls_result(res),
                ]))
            })
            .expect_err("cached inline style error must surface as MountError::Style");
        assert!(
            matches!(err, MountError::Style(StyleMountError::Capability { .. })),
            "expected Capability error, got {err:?}"
        );
    }

    #[test]
    fn caller_static_class_beats_child_root_dynamic_class_on_mount_and_refresh() {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let caller_sheet = Sheet::try_intern_compiled_class(
            &["z-caller-static-probe"],
            CompiledSheet::parse_css(
                ".z-caller-static-probe { background-color: rgb(255, 0, 0); }",
                CapabilityMatrix::CURRENT,
            )
            .expect("caller css"),
        )
        .expect("intern caller");

        runtime
            .mount(move || {
                let cls = signal("bg-blue-500".to_owned());
                let child = zenui_view::component("Child", move || {
                    Ok(MountPlan::new(vec![
                        element("view", vec![semantic_label("root")], Vec::new())
                            .with_dynamic_class(cls.into()),
                    ]))
                })
                .with_caller_sheet(caller_sheet);
                Ok(MountPlan::new(vec![
                    child,
                    element(
                        "button",
                        vec![
                            semantic_label("flip"),
                            on_click0(move || cls.set("bg-green-500".to_owned())),
                        ],
                        Vec::new(),
                    ),
                ]))
            })
            .expect("mount");

        for step in 0..2 {
            let snap = runtime.presentation().expect("snap");
            let el = snap.find_label("root").expect("root");
            let utils = el.style_set().parts().utilities().to_vec();
            assert_eq!(
                utils.len(),
                2,
                "step {step}: expected child + caller utilities"
            );
            assert!(
                std::ptr::eq(utils[1].sheet(), caller_sheet),
                "step {step}: parent caller sheet must remain last in utilities origin"
            );
            if step == 0 {
                runtime.click_label("flip").expect("flip");
            }
        }
    }

    #[test]
    fn inline_overflow_visible_overrides_class_overflow_hidden_for_clip_check() {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let hidden = Sheet::try_intern_compiled_class(
            &["overflow-hidden"],
            CompiledSheet::parse_css(
                ".overflow-hidden { overflow: hidden; }",
                CapabilityMatrix::CURRENT,
            )
            .expect("parse hidden"),
        )
        .expect("intern");
        let reset = InlineDecl::parse_css("overflow: visible", CapabilityMatrix::CURRENT)
            .expect("parse overflow visible");
        runtime
            .mount(move || {
                Ok(MountPlan::new(vec![
                    zenui_view::element("view", vec![semantic_label("box")], Vec::new())
                        .with_caller_sheet(hidden)
                        .with_inline_decls(reset),
                ]))
            })
            .expect("mount");
        let target_id = runtime
            .presentation()
            .expect("snap")
            .find_label("box")
            .expect("box")
            .id();
        let clips = {
            let state = runtime.state.borrow();
            let slot = state
                .elements
                .iter()
                .position(|el| el.id == target_id)
                .expect("mounted element");
            crate::runtime::observe::element_clips_vertically_for_test(&state, slot)
        };
        assert!(
            !clips,
            "inline `overflow: visible` must override `overflow-hidden` in vertical-clip detection"
        );
    }

    #[test]
    fn element_style_set_overflow_matches_id_selector_and_enforces_dynamic_class_caps() {
        let sheet = Sheet::try_intern_compiled_class(
            &["id-overflow-probe"],
            CompiledSheet::parse_css(
                "#scroll-box { overflow-x: hidden; overflow-y: auto; }",
                CapabilityMatrix::CURRENT,
            )
            .expect("parse"),
        )
        .expect("intern");
        let mut compose = ComposeInput::default();
        compose.push_scope(SheetRef::new(sheet));
        let style_set = Compose::run(compose).expect("compose");
        let attrs = vec![SnapshotAttr::new(
            "id",
            SnapshotValue::Text(String::from("scroll-box")),
        )];
        let (ox, oy) = element_style_set_overflow(
            "view",
            &attrs,
            &SnapshotSemantics::default(),
            false,
            style_set,
            &[],
        );
        assert_eq!(ox, Some(OverflowVal::Hidden));
        assert_eq!(oy, Some(OverflowVal::Auto));

        // 校验动态 class 超长字节与超量 token 防护，防止恶意超长输入放大分配。
        let empty_base = ComposeInput::default();
        let oversized_bytes = "a ".repeat(MAX_DYNAMIC_CLASS_BYTES / 2 + 1);
        assert!(matches!(
            compile_dynamic_class_set(&oversized_bytes, &empty_base, 0),
            Err(StyleMountError::Capacity(_))
        ));
        let oversized_tokens = "a ".repeat(MAX_DYNAMIC_CLASS_TOKENS + 1);
        assert!(matches!(
            compile_dynamic_class_set(&oversized_tokens, &empty_base, 0),
            Err(StyleMountError::Capacity(_))
        ));
    }

    #[test]
    fn dynamic_css_color_memo_chain_inside_for_updates_on_store_commit() {
        use crate::prelude::*;
        use zenui_style::{Color, token::ColorToken};
        use zenui_view::{
            ForStore, MountPlan, PlanNode, Read, element, for_each, keyed_attr, on_change,
            on_click0, semantic_label,
        };

        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                let todos = Store::new();
                let visible = memo(move || todos.rows(Filter::All));
                Ok(MountPlan::new(vec![
                    element(
                        "button",
                        vec![
                            semantic_label("Add A"),
                            on_click0(move || {
                                let _ = Transaction::new().write(todos.insert("A")).finish();
                            }),
                        ],
                        Vec::new(),
                    ),
                    for_each(
                        todos.for_source(visible),
                        |row: &crate::TodoRow| row.id,
                        move |row| {
                            let todo = row.key();
                            let completed = todos.completed(todo);
                            let done = memo(move || completed.get().is_ok_and(|d| d));
                            let tint = memo(move || {
                                if done.get() {
                                    Color::Token(ColorToken::MutedForeground)
                                } else {
                                    Color::Token(ColorToken::Foreground)
                                }
                            });
                            Ok(MountPlan::new(vec![element(
                                "view",
                                Vec::new(),
                                vec![
                                    element(
                                        "checkbox",
                                        vec![
                                            keyed_attr(
                                                "checked",
                                                zenui_style::vocabulary::AttrKey::Checked,
                                                completed,
                                            ),
                                            semantic_label("Complete A"),
                                            on_change(move |event: &mut crate::ChangeEvent| {
                                                let d = event.proposed();
                                                let _ = Transaction::new()
                                                    .write(todos.set_completed(todo, d))
                                                    .finish();
                                            }),
                                        ],
                                        Vec::new(),
                                    ),
                                    element(
                                        "text",
                                        vec![semantic_label("RowA")],
                                        vec![PlanNode::Text(Read::Static("A".to_owned()))],
                                    )
                                    .with_css_style("color", tint),
                                ],
                            )]))
                        },
                    ),
                ]))
            })
            .expect("mount");
        runtime.click_label("Add A").expect("add A");
        let before = runtime
            .presentation()
            .expect("before")
            .find_label("RowA")
            .expect("RowA")
            .inline_decls()
            .to_vec();
        assert_eq!(before.len(), 1);
        runtime.change("Complete A", true).expect("complete A");
        let after = runtime
            .presentation()
            .expect("after")
            .find_label("RowA")
            .expect("RowA")
            .inline_decls()
            .to_vec();
        assert_ne!(
            before, after,
            "two-hop memo style:color inside For must update when completed changes"
        );
    }

    #[test]
    fn single_property_style_rejects_semicolon_smuggling_at_mount_and_refresh() {
        let mut rt = Runtime::with_clock(FakeClock::new());
        let err = rt
            .mount(|| {
                Ok(MountPlan::new(vec![
                    element("view", Vec::new(), Vec::new())
                        .with_css_style("width", "10px; background-color: red"),
                ]))
            })
            .expect_err("smuggled declaration must be rejected at mount");
        assert!(matches!(err, MountError::Style(_)), "{err:?}");

        // 动态刷新偷渡第二条声明时必须拒绝，保留先前已提交声明并记录诊断。
        let mut rt2 = Runtime::with_clock(FakeClock::new());
        rt2.mount(|| {
            let w = signal(String::from("10px"));
            Ok(MountPlan::new(vec![
                element("view", vec![semantic_label("box")], Vec::new()).with_css_style("width", w),
                element(
                    "button",
                    vec![
                        semantic_label("smuggle"),
                        on_click0(move || w.set(String::from("20px; background-color: red"))),
                    ],
                    Vec::new(),
                ),
            ]))
        })
        .expect("mount");
        let before = rt2
            .presentation()
            .expect("before")
            .find_label("box")
            .expect("box")
            .inline_decls()
            .to_vec();
        assert_eq!(before.len(), 1);
        rt2.click_label("smuggle").expect("smuggle click");
        let after = rt2
            .presentation()
            .expect("after")
            .find_label("box")
            .expect("box")
            .inline_decls()
            .to_vec();
        assert_eq!(
            after, before,
            "smuggled refresh must not commit or inject extra declarations"
        );
        assert!(
            rt2.take_diagnostics()
                .iter()
                .any(|d| matches!(d, RuntimeDiagnostic::StyleUpdateFailed { .. })),
            "smuggled refresh must emit StyleUpdateFailed diagnostic"
        );
    }

    #[test]
    fn part_context_multi_dynamic_classes_and_caller_inline_precedence() {
        use crate::prelude::*;
        use zenui_style::cascade::{
            ColorRgba, Environment, Facts, Inherited, LengthPercentage, NodeFacts, Resolve,
        };
        use zenui_view::{ForStore, PartContext, for_each};

        let mut rt = Runtime::with_clock(FakeClock::new());
        rt.mount(|| {
            let p1_cls = signal(String::from("p-1"));
            let p2_cls = signal(String::from("text-xs"));
            let el_cls = signal(String::from("p-4"));
            let part_dyn_color = signal(String::from("rgb(255, 0, 0)"));

            let part = PartContext::new()
                .class_input(p1_cls)
                .css_style("background-color", "rgb(10, 20, 30)")
                .css_style("color", part_dyn_color)
                .merge(PartContext::new().class_input(p2_cls));

            let caller_inline = InlineDecl::parse_css(
                "background-color: rgb(1, 2, 3); color: rgb(4, 5, 6)",
                CapabilityMatrix::CURRENT,
            )
            .expect("caller inline");
            let node = part
                .apply_to(
                    element("view", vec![semantic_label("target")], Vec::new())
                        .with_dynamic_class(el_cls.into())
                        .with_inline_decls(caller_inline),
                )
                .expect("apply_to");

            // 验证 `For::with_dynamic_class` 同样作用于行根节点并响应刷新。
            let todos = Store::new();
            let visible = memo(move || todos.rows(Filter::All));
            let row_cls = signal(String::from("p-2"));
            let rows_node = for_each(
                todos.for_source(visible),
                |row: &crate::TodoRow| row.id,
                |_| {
                    Ok(MountPlan::new(vec![element(
                        "view",
                        vec![semantic_label("row")],
                        Vec::new(),
                    )]))
                },
            )
            .with_dynamic_class(row_cls.into());

            Ok(MountPlan::new(vec![
                node,
                rows_node,
                element(
                    "button",
                    vec![
                        semantic_label("seed"),
                        on_click0(move || {
                            let _ = Transaction::new().write(todos.insert("Item1")).finish();
                        }),
                    ],
                    Vec::new(),
                ),
                element(
                    "button",
                    vec![
                        semantic_label("flip"),
                        on_click0(move || {
                            p1_cls.set(String::from("p-8"));
                            el_cls.set(String::from(""));
                            part_dyn_color.set(String::from("rgb(0, 255, 0)"));
                            row_cls.set(String::from("p-6"));
                        }),
                    ],
                    Vec::new(),
                ),
            ]))
        })
        .expect("mount");
        rt.click_label("seed").expect("seed row");

        let resolve_el = |el: &zenui_presentation::SnapshotElement| {
            let env = Environment::new();
            let mut facts_node = NodeFacts::new("view");
            el.style_set().with_parts(|parts| {
                for s in parts.utilities() {
                    if let Some(toks) = s.sheet().tokens() {
                        for &t in toks {
                            facts_node.classes.push(t.to_owned());
                        }
                    }
                }
            });
            Resolve::run_with_extra_inline(
                ResolveInput::new(
                    el.style_set(),
                    &Facts::standalone(facts_node),
                    &Inherited::root(&env),
                    &env,
                    ThemeGeneration::INITIAL,
                ),
                el.inline_decls(),
            )
            .expect("resolve")
            .style
        };
        let pad_px = |lp: LengthPercentage| match lp {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px padding, got {other:?}"),
        };

        let snap = rt.presentation().expect("initial");
        let target = snap.find_label("target").expect("target");
        let st = resolve_el(target);
        // 元素动态 class `p-4`（16px）胜过部件动态 class `p-1`（4px），且第二条部件动态 class `text-xs` 仍保留。
        assert!((pad_px(st.layout.padding.top) - 16.0).abs() < 0.1);
        assert!((st.text.font_size.to_f64_px() - 12.0).abs() < 0.1);
        // 调用方静态 `style="..."` 胜过部件静态与动态 `css_style`。
        assert_eq!(st.paint.background_color, ColorRgba::new(1, 2, 3, 255));
        assert_eq!(st.text.color, ColorRgba::new(4, 5, 6, 255));
        let row_st = resolve_el(snap.find_label("row").expect("row"));
        assert!((pad_px(row_st.layout.padding.top) - 8.0).abs() < 0.1);

        // 刷新后：`el_cls` 清空、`p1_cls` 变为 `p-8`（32px）立即生效；调用方 `color` 依然压过部件动态更新；For 行变为 `p-6`（24px）。
        rt.click_label("flip").expect("flip");
        let snap2 = rt.presentation().expect("after flip");
        let st2 = resolve_el(snap2.find_label("target").expect("target"));
        assert!((pad_px(st2.layout.padding.top) - 32.0).abs() < 0.1);
        assert!((st2.text.font_size.to_f64_px() - 12.0).abs() < 0.1);
        assert_eq!(st2.text.color, ColorRgba::new(4, 5, 6, 255));
        let row_st2 = resolve_el(snap2.find_label("row").expect("row"));
        assert!((pad_px(row_st2.layout.padding.top) - 24.0).abs() < 0.1);
    }

    #[test]
    fn inline_folding_preserves_shorthand_transitive_and_mixed_case_source_order() {
        use crate::prelude::*;
        use zenui_style::cascade::{
            ColorRgba, Environment, Facts, Inherited, LengthPercentage, NodeFacts, Resolve,
            StandardProperty,
        };
        use zenui_view::PartContext;

        // 单源 `StandardProperty::may_overlap` 的对称性、别名与 `all` 语义检查。
        assert!(StandardProperty::PaddingTop.may_overlap(StandardProperty::Padding));
        assert!(StandardProperty::Padding.may_overlap(StandardProperty::PaddingTop));
        assert!(StandardProperty::PaddingInline.may_overlap(StandardProperty::Padding));
        assert!(StandardProperty::WhiteSpace.may_overlap(StandardProperty::TextWrap));
        assert!(StandardProperty::WebkitUserSelect.may_overlap(StandardProperty::UserSelect));
        assert!(StandardProperty::All.may_overlap(StandardProperty::Color));
        assert!(!StandardProperty::All.may_overlap(StandardProperty::Direction));
        assert!(!StandardProperty::Color.may_overlap(StandardProperty::PaddingLeft));

        let mut rt = Runtime::with_clock(FakeClock::new());
        rt.mount(|| {
            let dyn_pt = signal(String::from("24px"));
            let dyn_pi = signal(String::from("30px"));
            let dyn_bw = signal(String::from("4px"));
            let dyn_color = signal(String::from("rgb(255, 0, 0)"));

            // 1) 动态长手 + 调用方静态简写 + 后续静态长手（传递屏障）+ 不相关静态属性（仍折叠进 StyleSet）。
            let shorthand_node = PartContext::new()
                .css_style("padding-top", dyn_pt)
                .apply_to(
                    element("view", vec![semantic_label("shorthand")], Vec::new())
                        .with_inline_decls(
                            InlineDecl::parse_css(
                                "padding: 8px; padding-bottom: 18px; opacity: 0.5",
                                CapabilityMatrix::CURRENT,
                            )
                            .expect("shorthand inline"),
                        ),
                )
                .expect("apply shorthand");

            // 2) 动态逻辑简写 `padding-inline` + 调用方静态简写 `padding: 10px`。
            let logical_shorthand_node = PartContext::new()
                .css_style("padding-inline", dyn_pi)
                .apply_to(
                    element("view", vec![semantic_label("logical-shorthand")], Vec::new())
                        .with_inline_decls(
                            InlineDecl::parse_css("padding: 10px", CapabilityMatrix::CURRENT)
                                .expect("logical inline"),
                        ),
                )
                .expect("apply logical shorthand");

            // 3) 动态 `border-width` + 静态 `border-inline`（重叠）+ 静态 `border-left-color`（仅与前者传递重叠）。
            let transitive_border_node = PartContext::new()
                .css_style("border-width", dyn_bw)
                .apply_to(
                    element("view", vec![semantic_label("transitive-border")], Vec::new())
                        .with_inline_decls(
                            InlineDecl::parse_css(
                                "border-inline: 2px solid rgb(200, 0, 0); border-left-color: rgb(0, 0, 200)",
                                CapabilityMatrix::CURRENT,
                            )
                            .expect("border inline"),
                        ),
                )
                .expect("apply transitive border");

            // 4) 混合大小写动态 `Color` + 调用方静态 `color` 与 `padding-inline-start` → `padding-left` 顺序。
            let mixed_case_node = PartContext::new()
                .css_style("Color", dyn_color)
                .apply_to(
                    element("view", vec![semantic_label("mixed-case")], Vec::new())
                        .with_inline_decls(
                            InlineDecl::parse_css(
                                "color: rgb(9, 8, 7); padding-inline-start: 10px; padding-left: 20px",
                                CapabilityMatrix::CURRENT,
                            )
                            .expect("mixed case inline"),
                        ),
                )
                .expect("apply mixed case");

            // 5) 动态 `color` + 调用方 `all: unset` + 后续 `display`/`cursor`/`opacity`（全部受 `all` 屏障保序）。
            let all_node = PartContext::new()
                .css_style("color", dyn_color)
                .apply_to(
                    element("view", vec![semantic_label("all-reset")], Vec::new())
                        .with_inline_decls(
                            InlineDecl::parse_css(
                                "all: unset; display: block; cursor: default; opacity: 0.25",
                                CapabilityMatrix::CURRENT,
                            )
                            .expect("all inline"),
                        ),
                )
                .expect("apply all");

            Ok(MountPlan::new(vec![
                shorthand_node,
                logical_shorthand_node,
                transitive_border_node,
                mixed_case_node,
                all_node,
            ]))
        })
        .expect("mount");

        let resolve_el = |el: &zenui_presentation::SnapshotElement| {
            let env = Environment::new();
            Resolve::run_with_extra_inline(
                ResolveInput::new(
                    el.style_set(),
                    &Facts::standalone(NodeFacts::new("view")),
                    &Inherited::root(&env),
                    &env,
                    ThemeGeneration::INITIAL,
                ),
                el.inline_decls(),
            )
            .expect("resolve")
            .style
        };
        let pad_px = |lp: LengthPercentage| match lp {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px padding, got {other:?}"),
        };

        let snap = rt.presentation().expect("snap");

        // 1) `padding: 8px` 覆盖动态 `padding-top: 24px`，且后续 `padding-bottom: 18px` 胜过 `padding: 8px`；
        //    不相关的 `opacity: 0.5` 安全折叠进 `StyleSet::inline`（不留在动态 `inline_decls` 里）。
        let el1 = snap.find_label("shorthand").expect("shorthand");
        let st1 = resolve_el(el1);
        assert!((pad_px(st1.layout.padding.top) - 8.0).abs() < 0.1);
        assert!((pad_px(st1.layout.padding.bottom) - 18.0).abs() < 0.1);
        assert!((st1.paint.opacity.to_f64() - 0.5).abs() < 1e-3);
        assert!(
            el1.inline_decls()
                .iter()
                .all(|d| d.decl().property != PropertyId::Standard(StandardProperty::Opacity)),
            "unrelated static opacity should fold into StyleSet inline"
        );

        // 2) `padding: 10px` 胜过前置动态 `padding-inline: 30px`。
        let st2 = resolve_el(snap.find_label("logical-shorthand").expect("logical"));
        assert!((pad_px(st2.layout.padding.left) - 10.0).abs() < 0.1);
        assert!((pad_px(st2.layout.padding.right) - 10.0).abs() < 0.1);

        // 3) `border-left-color` 胜过前置静态 `border-inline`（尽管它不与动态 `border-width` 直接重叠）。
        let st3 = resolve_el(snap.find_label("transitive-border").expect("border"));
        assert_eq!(st3.paint.border_color.left, ColorRgba::new(0, 0, 200, 255));
        assert_eq!(st3.paint.border_color.right, ColorRgba::new(200, 0, 0, 255));

        // 4) 混合大小写 `Color` 被后续 `color` 覆盖，且 `padding-inline-start` → `padding-left` 保持源序。
        let st4 = resolve_el(snap.find_label("mixed-case").expect("mixed"));
        assert_eq!(st4.text.color, ColorRgba::new(9, 8, 7, 255));
        assert!((pad_px(st4.layout.padding.left) - 20.0).abs() < 0.1);

        // 5) `all: unset` 覆盖动态 `color`，且后续 `opacity: 0.25` 不被 `all: unset` 反转覆盖。
        let st5 = resolve_el(snap.find_label("all-reset").expect("all"));
        assert_ne!(st5.text.color, ColorRgba::new(255, 0, 0, 255));
        assert!((st5.paint.opacity.to_f64() - 0.25).abs() < 1e-3);
    }

    #[test]
    fn override_inlines_beat_component_dynamic_longhands_and_preserve_shorthand_order() {
        use zenui_style::cascade::{
            CapabilityMatrix, Environment, Facts, Inherited, InlineDecl, LengthPercentage,
            NodeFacts, Resolve, ResolveInput, ThemeGeneration,
        };
        use zenui_view::{MountPlan, PartContext, element, on_click0, semantic_label};

        let mut rt = Runtime::new();
        rt.mount(move || {
            let dyn_pt = crate::signal::signal(String::from("24px"));
            let comp_el = element("view", vec![semantic_label("override-target")], Vec::new())
                .with_css_style("padding-top", dyn_pt);
            let overrides = PartContext::new()
                .inline_decl(
                    InlineDecl::parse_css("padding: 12px", CapabilityMatrix::CURRENT)
                        .expect("override shorthand")[0],
                )
                .css_style("padding-bottom", "30px");
            let node = overrides
                .apply_overrides_to(comp_el)
                .expect("apply overrides");
            let bump = element(
                "button",
                vec![
                    semantic_label("bump-top"),
                    on_click0(move || dyn_pt.set(String::from("40px"))),
                ],
                Vec::new(),
            );
            Ok(MountPlan::new(vec![node, bump]))
        })
        .expect("mount");

        let resolve_pad = |rt: &Runtime| {
            let snap = rt.presentation().expect("snap");
            let el = snap.find_label("override-target").expect("target");
            let env = Environment::new();
            let style = Resolve::run_with_extra_inline(
                ResolveInput::new(
                    el.style_set(),
                    &Facts::standalone(NodeFacts::new("view")),
                    &Inherited::root(&env),
                    &env,
                    ThemeGeneration::INITIAL,
                ),
                el.inline_decls(),
            )
            .expect("resolve")
            .style;
            let px = |lp: LengthPercentage| match lp {
                LengthPercentage::Px(v) => v.to_f64_px(),
                other => panic!("expected px, got {other:?}"),
            };
            (
                px(style.layout.padding.top),
                px(style.layout.padding.bottom),
            )
        };

        let (top, bottom) = resolve_pad(&rt);
        assert!(
            (top - 12.0).abs() < 0.1,
            "call-site shorthand padding: 12px must override component dynamic padding-top, got {top}"
        );
        assert!(
            (bottom - 30.0).abs() < 0.1,
            "call-site padding-bottom: 30px must override padding: 12px, got {bottom}"
        );

        // 动态长属性更新后，调用点简写仍必须保持严格后胜源序。
        rt.click_label("bump-top").expect("update");
        let (top_after, bottom_after) = resolve_pad(&rt);
        assert!((top_after - 12.0).abs() < 0.1);
        assert!((bottom_after - 30.0).abs() < 0.1);
    }
}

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
#[cfg(feature = "dynamic-class")]
use std::convert::Infallible;

use zenui_presentation::{SnapshotAttr, SnapshotSemantics, SnapshotValue};
#[cfg(not(feature = "dynamic-class"))]
use zenui_style::cascade::CompiledSheet;
use zenui_style::cascade::{
    CapabilityMatrix, Compose, ComposeInput, DeclInternError, Environment, Facts, Inherited,
    InlineDecl, NodeFacts, OverflowVal, PropertyId, Resolve, ResolveInput, Sheet, SheetParseError,
    SheetRef, StandardProperty, StyleSet, StyleSetInternError, ThemeGeneration,
};
use zenui_style::is_builtin_marker_class;
#[cfg(feature = "dynamic-class")]
use zenui_tailwind::lower::LowerError;
#[cfg(feature = "dynamic-class")]
use zenui_tailwind::utility::DesignSystem;
use zenui_view::{CssInlineStyle, CssStyleValue, PartInline, Read, StyleMountError};

use super::*;

/// 线程局部动态 class 编译缓存的条目上限，避免异常动态输入导致内存无界增长。
#[cfg(feature = "dynamic-class")]
const MAX_RUNTIME_CLASS_CACHE_ENTRIES: usize = 4_096;

/// 单次动态 `class={expr}` 求值允许的最大字节数与 token 数，防止畸形输入在切分阶段触发超大分配。
const MAX_DYNAMIC_CLASS_BYTES: usize = 65_536;
const MAX_DYNAMIC_CLASS_TOKENS: usize = 4_096;

/// 动态 `class={expr}` 绑定的底层槽位类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DynamicClassKind {
    Text,
    Sheet,
}

/// 单条动态 `class={expr}` 绑定的运行时状态。
#[derive(Clone, Debug)]
pub(crate) struct DynamicClassEntry {
    pub(crate) binding: BindingRef,
    pub(crate) kind: DynamicClassKind,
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

pub(crate) fn parse_typed_length_inline(
    property: &'static str,
    value: zenui_style::Length,
) -> Result<Vec<InlineDecl>, StyleMountError> {
    InlineDecl::from_typed_length(property, value, CapabilityMatrix::CURRENT)
        .map_err(sheet_parse_error_to_style_error)
}

fn parse_typed_color_inline(
    property: &'static str,
    value: zenui_style::Color,
) -> Result<Vec<InlineDecl>, StyleMountError> {
    InlineDecl::from_typed_color(property, value, CapabilityMatrix::CURRENT)
        .map_err(sheet_parse_error_to_style_error)
}

fn parse_typed_opacity_inline(
    property: &'static str,
    value: zenui_style::Opacity,
) -> Result<Vec<InlineDecl>, StyleMountError> {
    InlineDecl::from_typed_opacity(property, value, CapabilityMatrix::CURRENT)
        .map_err(sheet_parse_error_to_style_error)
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
            if guard.total_entries >= MAX_INLINE_DECL_CACHE_ENTRIES {
                guard.by_prop.clear();
                guard.total_entries = 0;
            }
            let inner = guard.by_prop.entry(property.into()).or_default();
            if inner.insert(value.into(), parsed.clone()).is_none() {
                guard.total_entries += 1;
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
                let decls = parse_typed_length_inline(item.property, *v)?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Length(Read::Once(once)) => {
                let v = once.clone().into_inner();
                let decls = parse_typed_length_inline(item.property, v)?;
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
                let decls = parse_typed_color_inline(item.property, *v)?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Color(Read::Once(once)) => {
                let v = once.clone().into_inner();
                let decls = parse_typed_color_inline(item.property, v)?;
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
                let decls = parse_typed_opacity_inline(item.property, *v)?;
                push_static_decls(decls, deferred_props, leading_static, seeds);
            }
            CssStyleValue::Opacity(Read::Once(once)) => {
                let v = once.clone().into_inner();
                let decls = parse_typed_opacity_inline(item.property, v)?;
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

#[cfg(feature = "dynamic-class")]
#[derive(Clone)]
struct CachedClassCompilation {
    sheet: &'static Sheet,
    unknown: Vec<String>,
}

#[cfg(feature = "dynamic-class")]
struct RuntimeClassCache {
    ds: DesignSystem,
    entries: HashMap<Vec<String>, CachedClassCompilation>,
}

#[cfg(feature = "dynamic-class")]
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

#[cfg(feature = "dynamic-class")]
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

#[cfg(feature = "dynamic-class")]
thread_local! {
    static CLASS_CACHE: RefCell<RuntimeClassCache> = RefCell::new(RuntimeClassCache::new());
}

/// 将 `StyleSetInternError` 归一为结构化 [`StyleMountError`]。
pub(crate) fn intern_error_to_style_error(err: StyleSetInternError) -> StyleMountError {
    match err {
        StyleSetInternError::ClassSheetCapacity { .. } => {
            StyleMountError::Capacity("class token sheet interner reached its capacity limit")
        }
        StyleSetInternError::InvalidCompiledBlob => StyleMountError::Parse(
            "compiled style blob failed decode or capability verification".to_owned(),
        ),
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

    #[cfg(feature = "dynamic-class")]
    {
        let compiled = CLASS_CACHE.with(|cache| {
            cache
                .borrow_mut()
                .compile_or_get(&canonical, &raw_tokens, is_allowed_unknown)
        })?;
        Ok(Some(SheetRef::new(compiled.sheet)))
    }
    #[cfg(not(feature = "dynamic-class"))]
    {
        // 关闭 `dynamic-class` 时只允许内置标记类与作用域 `css!` 钩子类，其余动态工具类返回显式能力错误；
        // 使用独立共享空 `CompiledSheet` 经 `try_intern_compiled_class` 驻留，绝不触碰全局 Tailwind 下沉池
        // `lowered_class_sheet_pool()`，避免与编译期静态 `class="..."` 互相污染。
        for &tok in &raw_tokens {
            if !is_allowed_unknown(tok) {
                return Err(StyleMountError::Capability {
                    target: String::from("dynamic-class"),
                    message: format!(
                        "runtime Tailwind class `{tok}` requires the `dynamic-class` feature"
                    ),
                });
            }
        }
        static EMPTY_MARKER_COMPILED: std::sync::OnceLock<CompiledSheet> =
            std::sync::OnceLock::new();
        let empty = EMPTY_MARKER_COMPILED
            .get_or_init(CompiledSheet::empty)
            .clone();
        let refs: Vec<&str> = canonical.iter().map(String::as_str).collect();
        let sheet = Sheet::try_intern_compiled_class(&refs, empty).map_err(|_| {
            StyleMountError::Capacity("class token sheet interner reached its capacity limit")
        })?;
        Ok(Some(SheetRef::new(sheet)))
    }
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
    to_decls: impl FnOnce(&'static str, &T) -> Result<Vec<InlineDecl>, StyleMountError>,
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
                match to_decls(property, &next_val) {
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
    let candidates = with_state(|state| {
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
            out.push((idx, item.property, binding, item.kind, source));
        }
        out
    });
    if candidates.is_empty() {
        return (false, false);
    }
    for &(_, _, _, _, source) in &candidates {
        source.ensure_clean();
    }
    let plans = with_state(|state| {
        let Some(table) = state.nodes.binding_table(tree) else {
            return Vec::new();
        };
        candidates
            .into_iter()
            .filter(|&(_, _, binding, _, source)| {
                source.is_disposed(state)
                    || table.has_fault(binding)
                    || table.last_epoch(binding) != source.change_epoch(state)
                    || source.is_dirty(state)
            })
            .collect::<Vec<_>>()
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
                |prop, s| parse_css_inline_value(prop, s),
                &mut any_changed,
                &mut any_fault,
            ),
            CssStyleKind::Length => refresh_css_style_typed::<zenui_style::Length>(
                target,
                |prop, v| parse_typed_length_inline(prop, *v),
                &mut any_changed,
                &mut any_fault,
            ),
            CssStyleKind::Color => refresh_css_style_typed::<zenui_style::Color>(
                target,
                |prop, v| parse_typed_color_inline(prop, *v),
                &mut any_changed,
                &mut any_fault,
            ),
            CssStyleKind::Opacity => refresh_css_style_typed::<zenui_style::Opacity>(
                target,
                |prop, v| parse_typed_opacity_inline(prop, *v),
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
            SnapshotValue::StaticText(text) => {
                if attr.name() == "id" {
                    node = node.with_id(*text);
                }
                node = node.with_attr(attr.name(), *text);
            }
            SnapshotValue::SharedText(text) => {
                if attr.name() == "id" {
                    node = node.with_id(text.as_ref());
                }
                node = node.with_attr(attr.name(), text.as_ref());
            }
            SnapshotValue::Bool(true) => {
                node = node.with_attr(attr.name(), "");
            }
            SnapshotValue::Bool(false) | SnapshotValue::Icon(_) | SnapshotValue::Image(_) => {}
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
    enum CommittedClass {
        Text(Option<String>),
        Sheet(Option<SheetRef>),
    }
    enum EvalClass {
        Text(ReadValue<String>),
        Sheet(ReadValue<SheetRef>),
    }
    enum NextClassVal {
        Text {
            committed: Option<String>,
            next_text: String,
        },
        Sheet {
            committed: Option<SheetRef>,
            next_sheet_ref: SheetRef,
        },
    }

    let candidate_sources: Vec<ReadSlot> = with_state(|state| {
        let Some(dyn_class) = state.element_dynamic_class(id) else {
            return Vec::new();
        };
        let Some(table) = state.nodes.binding_table(tree) else {
            return Vec::new();
        };
        dyn_class
            .entries
            .iter()
            .filter_map(|entry| table.read_slot(entry.binding))
            .filter(|source| !source.is_static())
            .collect()
    });
    for source in candidate_sources {
        source.ensure_clean();
    }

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
            let committed = match entry.kind {
                DynamicClassKind::Text => {
                    CommittedClass::Text(table.text_current(entry.binding).map(str::to_owned))
                }
                DynamicClassKind::Sheet => {
                    CommittedClass::Sheet(table.sheet_current(entry.binding))
                }
            };
            dirty.push((idx, entry.binding, entry.kind, source, committed));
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
    for (idx, binding, kind, source, committed) in dirty {
        let next = match kind {
            DynamicClassKind::Text => EvalClass::Text(source.evaluate::<String>()),
            DynamicClassKind::Sheet => EvalClass::Sheet(source.evaluate::<SheetRef>()),
        };
        evaluated.push((idx, binding, kind, source, committed, next));
    }

    struct PendingClassUpdate {
        idx: usize,
        binding: BindingRef,
        val: NextClassVal,
        next_sheet: Option<SheetRef>,
    }

    with_state(|state| {
        let mut any_fault = false;
        let mut pending_updates: Vec<PendingClassUpdate> = Vec::new();
        for (idx, binding, kind, source, committed, next) in evaluated {
            state.binding_evaluations = state.binding_evaluations.saturating_add(1);
            match (committed, next) {
                (CommittedClass::Text(committed), EvalClass::Text(ReadValue::Value(next_text))) => {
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
                                val: NextClassVal::Text {
                                    committed,
                                    next_text,
                                },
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
                (
                    CommittedClass::Sheet(committed),
                    EvalClass::Sheet(ReadValue::Value(next_sheet_ref)),
                ) => {
                    if let Some(epoch) = source.change_epoch(state) {
                        state
                            .nodes
                            .binding_table_mut(tree)
                            .record_epoch(binding, epoch);
                    }
                    let next_sheet = (!next_sheet_ref.is_empty()).then_some(next_sheet_ref);
                    let committed_sheet = committed.filter(|s| !s.is_empty());
                    let current_slot_sheet = next_slots.get(idx).and_then(|s| s.1);
                    if committed_sheet == next_sheet && current_slot_sheet == next_sheet {
                        if let Some(slot) = state
                            .nodes
                            .binding_table_mut(tree)
                            .slot_mut::<SheetRef>(binding)
                        {
                            slot.current = Some(next_sheet_ref);
                            slot.fault = None;
                        }
                        continue;
                    }
                    if let Some(slot_pair) = next_slots.get_mut(idx) {
                        slot_pair.1 = next_sheet;
                    }
                    pending_updates.push(PendingClassUpdate {
                        idx,
                        binding,
                        val: NextClassVal::Sheet {
                            committed,
                            next_sheet_ref,
                        },
                        next_sheet,
                    });
                }
                (_, EvalClass::Text(ReadValue::Fault(fault)))
                | (_, EvalClass::Sheet(ReadValue::Fault(fault))) => {
                    match kind {
                        DynamicClassKind::Text => {
                            if let Some(slot) = state
                                .nodes
                                .binding_table_mut(tree)
                                .slot_mut::<String>(binding)
                            {
                                slot.fault = Some(fault.clone());
                            }
                        }
                        DynamicClassKind::Sheet => {
                            if let Some(slot) = state
                                .nodes
                                .binding_table_mut(tree)
                                .slot_mut::<SheetRef>(binding)
                            {
                                slot.fault = Some(fault.clone());
                            }
                        }
                    }
                    state.record_read_fault(fault);
                    any_fault = true;
                }
                _ => unreachable!("dynamic class kind matches committed/eval variant"),
            }
        }
        if pending_updates.is_empty() {
            return (false, any_fault);
        }
        match compose_with_dynamic_sheets(&base_compose, next_slots) {
            Ok(new_style_set) => {
                let old_style_set = state.element_style_set(id);
                for update in pending_updates {
                    match update.val {
                        NextClassVal::Text {
                            committed,
                            next_text,
                        } => {
                            if let Some(slot) = state
                                .nodes
                                .binding_table_mut(tree)
                                .slot_mut::<String>(update.binding)
                            {
                                slot.fault = None;
                                slot.current = Some(next_text.clone());
                            }
                            state.record_binding_patch(
                                tree,
                                node,
                                BindingPart::Class(update.idx as u16),
                                committed,
                                Some(next_text),
                                None,
                            );
                        }
                        NextClassVal::Sheet {
                            committed,
                            next_sheet_ref,
                        } => {
                            if let Some(slot) = state
                                .nodes
                                .binding_table_mut(tree)
                                .slot_mut::<SheetRef>(update.binding)
                            {
                                slot.fault = None;
                                slot.current = Some(next_sheet_ref);
                            }
                            state.record_binding_patch(
                                tree,
                                node,
                                BindingPart::Class(update.idx as u16),
                                committed,
                                Some(next_sheet_ref),
                                None,
                            );
                        }
                    }
                    if let Some(dyn_state) = state.dynamic_classes.get_mut(&id)
                        && let Some(entry) = dyn_state.entries.get_mut(update.idx)
                    {
                        entry.sheet = update.next_sheet;
                    }
                }
                state.set_element_style_set(id, new_style_set);
                (old_style_set != new_style_set, any_fault)
            }
            Err(error) => {
                for update in pending_updates {
                    match update.val {
                        NextClassVal::Text { .. } => {
                            if let Some(slot) = state
                                .nodes
                                .binding_table_mut(tree)
                                .slot_mut::<String>(update.binding)
                            {
                                slot.fault = None;
                            }
                        }
                        NextClassVal::Sheet { .. } => {
                            if let Some(slot) = state
                                .nodes
                                .binding_table_mut(tree)
                                .slot_mut::<SheetRef>(update.binding)
                            {
                                slot.fault = None;
                            }
                        }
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
#[path = "style_mount_tests.rs"]
mod tests;

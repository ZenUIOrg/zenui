//! 根主题自定义属性表（[`ThemeVars`]）与纯主题快表缓存。
//!
//! 拆离自 `facts.rs` 以保持单文件体积克制；对外通过 `cascade::facts::ThemeVars`
//! 与 `cascade::ThemeVars` 原样重导出。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

#[cfg(feature = "runtime-css")]
use zenui_css_ir::parser::ParsedRule;
#[cfg(feature = "runtime-css")]
use zenui_css_ir::selector::{PseudoClass, SelectorList, SelectorProfile, SimpleSelector};
use zenui_css_ir::value::CssValue;
#[cfg(feature = "runtime-css")]
use zenui_css_ir::value::CssWideKeyword;
#[cfg(feature = "runtime-css")]
use zenui_css_parse::parser::parse_stylesheet;

#[cfg(feature = "runtime-css")]
use super::super::Importance;
use super::super::property::{CustomPropId, PropertyId};
use super::super::resolve_var::{
    has_real_attr_token, has_real_var_or_attr_token, parse_single_wide_keyword,
};
#[cfg(feature = "runtime-css")]
use super::super::sheet::LayerRankTable;
use super::super::theme_palette::{ThemeVarMask, TypedThemeEntry, theme_var_slot_from_name};
use super::super::value::DeclInternError;

/// 根主题自定义属性表（有序 `BTreeMap`，确定性遍历）。
static NEXT_THEME_CACHE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
struct CompiledThemeCache {
    theme_id: u64,
    is_pure_literal: bool,
    has_attr: bool,
    derived_dep_mask: ThemeVarMask,
    root_custom_props: Option<Arc<super::super::computed::CustomProps>>,
    parsed_values: HashMap<CustomPropId, OnceLock<Option<CssValue>>>,
}

/// 语义等价于位于作者级联最低层的 `@layer theme { :root, :host { --a: …; } }`：
/// - 在文档根节点（`:root`）上作为最低优先级主题声明生效，作者声明（含 `unset`/`inherit`/`revert`）覆盖之，`revert-layer` 可回退至主题层；
/// - 在经 [`super::super::Inherited::from_parent`] 传入的真实后代节点上不重复注入，完全沿父级计算结果继承；
/// - 在以 [`super::super::Inherited::root`] 独立解析的非根节点上代表自虚拟 `:root` 继承的可继承主题输出（`inherits: false` 仅作用于 `:root` 及同层别名，不穿透至后代）。
#[derive(Debug, Default)]
pub struct ThemeVars {
    vars: BTreeMap<CustomPropId, String>,
    /// 内建 `Theme` 投影写入的类型化条目与预归约值（避免运行期对 `"rgb(...)"`/`"calc(...)"` 重复词法化与复解析）。
    typed_entries: HashMap<CustomPropId, TypedThemeEntry>,
    revert_fallbacks: BTreeMap<CustomPropId, Vec<String>>,
    /// 不完整自定义主题缺失的必选语义令牌名（`--color-*`）；完整主题为空，热路径零开销。
    missing_required: BTreeSet<String>,
    /// 懒计算的纯主题快表缓存（预验证纯字面量、共享 `:root` `Arc<CustomProps>` 与按需 `CssValue` 解析槽）。
    compiled: OnceLock<CompiledThemeCache>,
}

impl Clone for ThemeVars {
    fn clone(&self) -> Self {
        Self {
            vars: self.vars.clone(),
            typed_entries: self.typed_entries.clone(),
            revert_fallbacks: self.revert_fallbacks.clone(),
            missing_required: self.missing_required.clone(),
            compiled: OnceLock::new(),
        }
    }
}

impl PartialEq for ThemeVars {
    fn eq(&self, other: &Self) -> bool {
        self.vars == other.vars
            && self.revert_fallbacks == other.revert_fallbacks
            && self.missing_required == other.missing_required
    }
}

impl Eq for ThemeVars {}

#[cfg(feature = "runtime-css")]
struct ThemeDeclCand {
    important: bool,
    cascade_rank: u32,
    logical_layer: u32,
    rule_idx: usize,
    decl_idx: usize,
    raw_value: String,
}

#[cfg(feature = "runtime-css")]
fn unwind_theme_winner(
    active: &mut Vec<ThemeDeclCand>,
    max_ll: &mut Option<u32>,
) -> Option<ThemeDeclCand> {
    while let Some(win) = active.pop() {
        if max_ll.is_some_and(|lim| win.logical_layer >= lim) {
            continue;
        }
        match parse_single_wide_keyword(&win.raw_value) {
            Some(CssWideKeyword::RevertLayer) => {
                *max_ll = Some(win.logical_layer);
            }
            Some(
                CssWideKeyword::Revert
                | CssWideKeyword::Initial
                | CssWideKeyword::Unset
                | CssWideKeyword::Inherit,
            ) => {
                active.clear();
                return None;
            }
            None => return Some(win),
        }
    }
    None
}

#[cfg(feature = "runtime-css")]
fn selector_targets_theme_root(selector: &SelectorList) -> bool {
    selector.selectors.iter().any(|complex| {
        complex.tail.is_empty()
            && complex.head.element.is_none()
            && complex.head.pseudo_element.is_none()
            && complex.head.simples.len() == 1
            && matches!(
                complex.head.simples[0],
                SimpleSelector::PseudoClass(PseudoClass::Root | PseudoClass::Host)
            )
    })
}

impl ThemeVars {
    /// 空主题变量表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一条主题自定义属性（名称须以 `--` 开头）。
    ///
    /// # Errors
    ///
    /// 名称不合法或属性驻留表满时返回 [`DeclInternError`]。
    pub fn insert(&mut self, name: &str, value: impl Into<String>) -> Result<(), DeclInternError> {
        let PropertyId::Custom(id) = PropertyId::try_from_css_name(name)? else {
            return Err(DeclInternError::UnknownProperty(name.to_owned()));
        };
        let val = zenui_css_value_parse::parser::recover_declaration_value_eof(&value.into());
        self.vars.insert(id, val);
        self.typed_entries.remove(&id);
        if let Some(slot) = theme_var_slot_from_name(name) {
            for entry in self.typed_entries.values_mut() {
                if entry.deps.contains(slot) {
                    entry.reduced = None;
                }
            }
        }
        self.revert_fallbacks.remove(&id);
        self.missing_required.remove(name);
        let _ = self.compiled.take();
        Ok(())
    }

    /// 供内建 [`crate::theme::Theme`] 投影直接写入已校验且类型化的主题变量（零 EOF 词法恢复与零运行期复解析）。
    pub(crate) fn insert_typed(
        &mut self,
        name: &str,
        raw: impl Into<String>,
        entry: TypedThemeEntry,
    ) -> Result<(), DeclInternError> {
        let PropertyId::Custom(id) = PropertyId::try_from_css_name(name)? else {
            return Err(DeclInternError::UnknownProperty(name.to_owned()));
        };
        self.vars.insert(id, raw.into());
        if let Some(slot) = theme_var_slot_from_name(name) {
            for (&other_id, other_entry) in &mut self.typed_entries {
                if other_id != id && other_entry.deps.contains(slot) {
                    other_entry.reduced = None;
                }
            }
        }
        self.typed_entries.insert(id, entry);
        self.revert_fallbacks.remove(&id);
        self.missing_required.remove(name);
        let _ = self.compiled.take();
        Ok(())
    }

    /// 标记一条由不完整主题显式缺失的语义自定义属性名（若表内已存在有效值则忽略）。
    pub(crate) fn mark_missing(&mut self, name: &str) {
        if CustomPropId::lookup_existing(name).is_some_and(|id| self.vars.contains_key(&id)) {
            return;
        }
        self.missing_required.insert(name.to_owned());
        let _ = self.compiled.take();
    }

    pub(crate) fn has_missing_required(&self) -> bool {
        !self.missing_required.is_empty()
    }

    pub(crate) fn is_missing_required(&self, name: &str) -> bool {
        self.missing_required.contains(name)
    }

    /// 解析无条件 `@layer theme { :root, :host { --a: ...; } }` 规则中的全部自定义属性；
    /// 带有 `@media`/`@supports`/`@container` 条件或非 `:root`/`:host` 选择器的规则不混入静态主题表。
    ///
    /// 按 CSS Cascade 5 在子层间正确展开 `revert-layer`（含 `!important` 反转级联与非反转逻辑层回退），
    /// 对 `revert`/`initial`/`unset`/`inherit` 显式清除下层胜出值，并为含 `var()` 的胜出项保留
    /// 下层 `revert-layer` 回退链以支持间接 `var(--missing, revert-layer)`。
    ///
    /// 注意：`ThemeVars` 是扁平化的最低层默认令牌表，其中的 `!important` 仅在主题 CSS 内部决定
    /// 令牌胜出顺序，不会反向压过 `StyleLayers` 中任意作者层声明；若需跨样式表的 `!important`
    /// 级联对抗，请改用 `StyleLayers::base` 传入 [`super::super::CompiledSheet`]。
    ///
    /// # Errors
    ///
    /// CSS 语法错误或驻留表容量耗尽时返回可读错误消息。
    #[cfg(feature = "runtime-css")]
    pub fn parse_theme_css(css: &str) -> Result<Self, String> {
        let parsed =
            parse_stylesheet(css, SelectorProfile::FullCascade).map_err(|e| e.to_string())?;
        let unconditional_layers: Vec<String> = parsed
            .layer_decls
            .iter()
            .filter(|d| d.conditions.is_empty())
            .map(|d| d.name.clone())
            .collect();
        let layer_table = LayerRankTable::from_layer_order(&unconditional_layers);
        let mut by_prop: BTreeMap<String, Vec<ThemeDeclCand>> = BTreeMap::new();
        for (rule_idx, rule) in parsed.rules.into_iter().enumerate() {
            if let ParsedRule::Style {
                selector,
                declarations,
                conditions,
                layer,
            } = rule
                && conditions.is_empty()
                && selector_targets_theme_root(&selector)
            {
                for (decl_idx, decl) in declarations.into_iter().enumerate() {
                    if PropertyId::is_valid_custom_name(&decl.property)
                        && zenui_css_value_parse::value::validate_declaration_value_str(
                            &decl.raw_value,
                            false,
                            true,
                        )
                        .is_ok()
                    {
                        let imp = if decl.important {
                            Importance::Important
                        } else {
                            Importance::Normal
                        };
                        let cascade_rank = layer_table.rank_for(layer.as_deref(), imp);
                        let logical_layer =
                            layer_table.rank_for(layer.as_deref(), Importance::Normal);
                        by_prop
                            .entry(decl.property)
                            .or_default()
                            .push(ThemeDeclCand {
                                important: decl.important,
                                cascade_rank,
                                logical_layer,
                                rule_idx,
                                decl_idx,
                                raw_value: decl.raw_value,
                            });
                    }
                }
            }
        }
        let mut staged: Vec<(String, String, Vec<String>)> = Vec::with_capacity(by_prop.len());
        for (property, mut cands) in by_prop {
            cands.sort_by_key(|c| (c.important, c.cascade_rank, c.rule_idx, c.decl_idx));
            let mut max_ll: Option<u32> = None;
            let Some(mut cur) = unwind_theme_winner(&mut cands, &mut max_ll) else {
                continue;
            };
            if !PropertyId::is_valid_custom_name(&property) {
                continue;
            }
            let top_raw = cur.raw_value.clone();
            let mut chain = Vec::new();
            if has_real_var_or_attr_token(&cur.raw_value) {
                while has_real_var_or_attr_token(&cur.raw_value) {
                    max_ll = Some(cur.logical_layer);
                    let Some(next_win) = unwind_theme_winner(&mut cands, &mut max_ll) else {
                        break;
                    };
                    chain.push(next_win.raw_value.clone());
                    cur = next_win;
                }
            }
            staged.push((property, top_raw, chain));
        }
        let names: Vec<&str> = staged.iter().map(|(prop, _, _)| prop.as_str()).collect();
        let ids = CustomPropId::try_intern_batch(&names).map_err(|e| e.to_string())?;
        let mut out = Self::new();
        for (id, (_, top_raw, chain)) in ids.into_iter().zip(staged) {
            out.vars.insert(id, top_raw);
            if !chain.is_empty() {
                out.revert_fallbacks.insert(id, chain);
            }
        }
        Ok(out)
    }

    /// 按自定义属性句柄读取原始主题值。
    pub fn get(&self, id: CustomPropId) -> Option<&str> {
        self.vars.get(&id).map(String::as_str)
    }

    /// 读取纯主题快表中的预归约值（对派生变量返回如 `"10px"` / `"calc(10px * 0.6)"`），未命中类型化表或缓存失效时回退原文。
    #[inline]
    pub(crate) fn reduced_get(&self, id: CustomPropId) -> Option<&str> {
        if let Some(entry) = self.typed_entries.get(&id)
            && let Some((reduced_raw, _)) = entry.reduced_pair()
        {
            return Some(reduced_raw);
        }
        self.vars.get(&id).map(String::as_str)
    }

    fn compiled_cache(&self) -> &CompiledThemeCache {
        self.compiled.get_or_init(|| {
            let mut is_pure = self.revert_fallbacks.is_empty() && self.missing_required.is_empty();
            let mut total_bytes = 0usize;
            let mut derived_dep_mask = ThemeVarMask::EMPTY;
            if is_pure {
                for (&id, raw) in &self.vars {
                    if let Some(typed) = self.typed_entries.get(&id) {
                        derived_dep_mask = derived_dep_mask.union(typed.deps);
                        let Some((reduced_raw, _)) = typed.reduced_pair() else {
                            is_pure = false;
                            break;
                        };
                        total_bytes = total_bytes.saturating_add(reduced_raw.len());
                        if total_bytes > super::super::resolve::MAX_ELEMENT_CUSTOM_PROP_BYTES
                            || reduced_raw.len() > super::super::resolve::MAX_VAR_EXPANDED_BYTES
                            || reduced_raw.contains('\0')
                        {
                            is_pure = false;
                            break;
                        }
                    } else {
                        total_bytes = total_bytes.saturating_add(raw.len());
                        let invalid_raw = has_real_var_or_attr_token(raw)
                            || parse_single_wide_keyword(raw).is_some()
                            || zenui_css_value_parse::value::validate_declaration_value_str(
                                raw, false, true,
                            )
                            .is_err();
                        if total_bytes > super::super::resolve::MAX_ELEMENT_CUSTOM_PROP_BYTES
                            || raw.len() > super::super::resolve::MAX_VAR_EXPANDED_BYTES
                            || raw.contains('\0')
                            || invalid_raw
                        {
                            is_pure = false;
                            break;
                        }
                    }
                }
            }
            let mut theme_id = 0u64;
            let mut root_custom_props = None;
            let mut parsed_values = HashMap::new();
            if is_pure {
                let mut map = BTreeMap::new();
                parsed_values.reserve(self.vars.len());
                for (&id, raw) in &self.vars {
                    if let Some(typed) = self.typed_entries.get(&id)
                        && let Some((reduced_raw, reduced_val)) = typed.reduced_pair()
                    {
                        map.insert(
                            id,
                            super::super::computed::CustomPropValue::Valid(reduced_raw.to_owned()),
                        );
                        let slot = OnceLock::new();
                        let _ = slot.set(Some(reduced_val.clone()));
                        parsed_values.insert(id, slot);
                    } else {
                        map.insert(
                            id,
                            super::super::computed::CustomPropValue::Valid(raw.clone()),
                        );
                        parsed_values.insert(id, OnceLock::new());
                    }
                }
                root_custom_props = (!map.is_empty())
                    .then(|| Arc::new(super::super::computed::CustomProps { values: map }));
                theme_id = NEXT_THEME_CACHE_ID.fetch_add(1, Ordering::Relaxed);
            }
            let has_attr = !is_pure
                && (self.vars.values().any(|raw| has_real_attr_token(raw))
                    || self
                        .revert_fallbacks
                        .values()
                        .any(|chain| chain.iter().any(|raw| has_real_attr_token(raw))));
            CompiledThemeCache {
                theme_id,
                is_pure_literal: is_pure,
                has_attr,
                derived_dep_mask,
                root_custom_props,
                parsed_values,
            }
        })
    }

    /// 主题表内全部条目是否均为已校验（或预归约）、无剩余 `var()`/`attr()` 且在元素字节预算内的快路径主题。
    #[inline]
    pub(crate) fn is_pure_literal(&self) -> bool {
        self.compiled_cache().is_pure_literal
    }

    /// 返回主题变量表中引用的可选渲染引擎能力位掩码（检测主题自定义属性中的 `attr(...)`）。
    #[inline]
    pub fn required_caps(&self) -> super::super::caps::CapabilityFlags {
        if self.compiled_cache().has_attr {
            super::super::caps::CapabilityFlags::CSS_ATTR
        } else {
            super::super::caps::CapabilityFlags::NONE
        }
    }

    /// 返回纯主题快表缓存的唯一单调实例标识（非纯快表返回 `None`）。
    #[inline]
    pub(crate) fn theme_cache_id(&self) -> Option<u64> {
        let cache = self.compiled_cache();
        (cache.is_pure_literal && cache.theme_id != 0).then_some(cache.theme_id)
    }

    /// 返回预归约派生变量（如 `--radius-*`、`--ring-width-focus`）所依赖的上游主题变量槽位掩码。
    #[inline]
    pub(crate) fn derived_dep_mask(&self) -> ThemeVarMask {
        self.compiled_cache().derived_dep_mask
    }

    /// 当主题表为纯字面量/预归约快表时，返回预构建的 `:root` 共享 `Arc<CustomProps>`（空表返回 `None`）。
    #[inline]
    pub(crate) fn root_custom_props(&self) -> Option<&Arc<super::super::computed::CustomProps>> {
        self.compiled_cache().root_custom_props.as_ref()
    }

    /// 对纯字面量或预归约主题变量返回其精确归约文本与预解析 `&CssValue`，零词法化、零分配直接借用。
    #[inline]
    pub(crate) fn cached_parsed_value(
        &self,
        id: CustomPropId,
    ) -> Option<(&str, Option<&CssValue>)> {
        let cache = self.compiled_cache();
        if !cache.is_pure_literal {
            return None;
        }
        let raw = cache
            .root_custom_props
            .as_ref()
            .and_then(|cp| cp.values.get(&id))
            .and_then(|v| v.as_valid())?;
        let slot = cache.parsed_values.get(&id)?;
        let parsed =
            slot.get_or_init(|| super::super::resolve_var::reparse_substituted_value("color", raw));
        Some((raw, parsed.as_ref()))
    }

    pub(crate) fn revert_layer_fallback(&self, id: CustomPropId, depth: usize) -> Option<&str> {
        self.revert_fallbacks
            .get(&id)
            .and_then(|chain| chain.get(depth))
            .map(String::as_str)
    }

    /// 迭代全部已登记主题变量（按句柄顺序确定性遍历）。
    pub fn iter(&self) -> impl Iterator<Item = (CustomPropId, &str)> {
        self.vars.iter().map(|(&id, v)| (id, v.as_str()))
    }

    /// 变量条数。
    pub fn len(&self) -> usize {
        self.vars.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }
}

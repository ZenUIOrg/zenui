//! `ComputedStyle` 热路径解耦装箱结构（ADR-0086 热路径解耦约定）。
//!
//! 将仅用于 CSSOM 文本保真、高对比度未强制回溯与 Tier-B 精确回退的稀疏字段外置到
//! [`CssomExtras`]（`Option<Box<CssomExtras>>`），并将仅供 `Inherited::from_parent` 传播
//! 的树/容器/祖先元数据外置到 [`PropagationState`]（`PropagationCarrier<Option<Box<PropagationState>>>`），
//! 在零破坏 Tier-B 语料等价的前提下大幅缩减 `ComputedStyle` 内联体积并避免 `CURRENT` 热路径
//! 无谓分配。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::color_eval::EvaluatedColor;
use super::color_spaces::ExactColor;
use super::computed::{
    ComputedStyle, ContainerTypeVal, CustomProps, LegacyJustifyItems, LineHeightExact,
    RegisteredProps, UnforcedColorSnapshot,
};
use super::computed_ancestors::{
    AncestorChain, ContainerFontMetrics, ContainerStyleSnapshot, ResolvedContainerEntry,
};
use super::facts::NodeId;
use super::property::{CustomPropId, StandardProperty};
use super::types::{BoxEdges, FixedPx, ForcedColorAdjust, ForcedColorsPref, MathF64};
use super::value::CascadeSystemColor;
use super::written::{CompactInheritedWritten, WrittenProperties};

/// 仅服务 CSSOM 文本保真、非 sRGB/系统色精确继承与 Tier-B 规则回退的稀疏装箱块。
///
/// 全默认值时由 `canonicalize_sparse_blocks` 折叠回 `None`，维持 `ComputedStyle` 严格 `Eq`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CssomExtras {
    /// 供显式 `inherit` 与 `@property` 传播的可继承已注册属性缓存。
    pub(crate) inherited_registered:
        Option<Arc<BTreeMap<CustomPropId, super::computed::CustomPropValue>>>,
    /// 非 sRGB `color`（如 `oklch(...)` / `oklab(...)`）的规范 CSS 文本。
    pub(crate) color_css: Option<Arc<str>>,
    /// 若 `color` 为 CSS Color 4 系统色，保留系统色语义以在 `forced-colors` 下正确继承与配对。
    pub(crate) color_system: Option<CascadeSystemColor>,
    /// `color` 的无损全精度快照（供 `currentColor` 与相对色继承）。
    pub(crate) color_exact: Option<ExactColor>,
    /// `text_scale != 1.0` 时为避免 `font-size` 绝对单位二次缩放保存的预去缩放自定义属性映射。
    pub(crate) font_size_custom_unscaled: Option<Arc<BTreeMap<CustomPropId, String>>>,
    /// `forced-colors: active` 覆盖作者 `color` 前的未强制计算色。
    pub(crate) unforced_color: Option<UnforcedColorSnapshot>,
    /// 非整数 `font-weight`（如 `402.5`、`1.25`）的无损精确值。
    pub(crate) font_weight_exact: Option<MathF64>,
    /// 超出定点范围的无单位/百分比 `line-height` 精确保真值。
    pub(crate) line_height_exact: Option<LineHeightExact>,
    /// 强类型字段无法无损重建规范 CSS 串时的稀疏文本覆盖表。
    pub(crate) computed_text_overrides: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
    /// 非 `color` 颜色属性保留的 CSS Color 4 系统色身份。
    pub(crate) system_color_props: Option<Arc<BTreeMap<StandardProperty, CascadeSystemColor>>>,
    /// 非 `color` 颜色属性保留的符号 `currentColor` 表达式模板。
    pub(crate) current_color_exprs: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
    /// 携带 `attr()` 污点的自定义属性集合。
    pub(crate) attr_tainted_custom: Option<Arc<BTreeSet<CustomPropId>>>,
    /// `justify-items: legacy <left|center|right>` 的可继承传统对齐状态。
    pub(crate) legacy_justify_items: Option<LegacyJustifyItems>,
    /// `animation-duration` 是否被显式声明或继承。
    pub(crate) animation_duration_explicit: bool,
    /// `animation-duration` 中尚未随 `animation-timeline` 折叠的含 `auto` 原值串。
    pub(crate) animation_duration_unresolved: Option<Arc<str>>,
    /// 被 `border-style: none|hidden` 归零的边若声明了非 `medium`(3px) 宽度，保存归零前四边宽度。
    pub(crate) border_width_unzeroed: Option<BoxEdges<FixedPx>>,
    /// 多图层 `background-*`/`mask-*` 的未展开继承种子。
    pub(crate) layer_inherit_seeds: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
}

impl CssomExtras {
    pub(crate) fn is_default(&self) -> bool {
        self.inherited_registered.is_none()
            && self.color_css.is_none()
            && self.color_system.is_none()
            && self.color_exact.is_none()
            && self.font_size_custom_unscaled.is_none()
            && self.unforced_color.is_none()
            && self.font_weight_exact.is_none()
            && self.line_height_exact.is_none()
            && self.computed_text_overrides.is_none()
            && self.system_color_props.is_none()
            && self.current_color_exprs.is_none()
            && self.attr_tainted_custom.is_none()
            && self.legacy_justify_items.is_none()
            && !self.animation_duration_explicit
            && self.animation_duration_unresolved.is_none()
            && self.border_width_unzeroed.is_none()
            && self.layer_inherit_seeds.is_none()
    }
}

/// 仅供 `Inherited::from_parent` 沿树传播的宿主/容器/祖先状态装箱块（不参与 `ComputedStyle` `Eq`）。
#[derive(Clone, Debug, Default)]
pub(crate) struct PropagationState {
    /// `:root` 元素计算得出的无损字号像素值。
    pub(crate) root_font_size_px: Option<MathF64>,
    /// `:root` 元素计算得出的无损行高像素值。
    pub(crate) root_line_height_px: Option<MathF64>,
    /// 祖先容器的字体度量链。
    pub(crate) ancestor_container_fonts: AncestorChain<ContainerFontMetrics>,
    /// 祖先容器样式查询快照链（`CURRENT` 热路径跳过构建）。
    pub(crate) ancestor_style_containers: AncestorChain<ContainerStyleSnapshot>,
    /// 已解析祖先容器链。
    pub(crate) ancestor_resolved_containers: AncestorChain<ResolvedContainerEntry>,
    /// 当前节点父级的继承自定义属性快照。
    pub(crate) parent_custom_props_snapshot: Option<Arc<CustomProps>>,
    /// 当前节点父级的已注册 `@property` 槽位快照。
    pub(crate) parent_slots_snapshot: Option<Arc<RegisteredProps>>,
    /// 当前节点是否拥有真实父元素（`:root` 为 `false`）。
    pub(crate) has_parent: bool,
    /// CSS 是否显式声明了 `container-type`。
    pub(crate) container_type_explicit: bool,
    /// CSS 是否显式声明了 `container-name`。
    pub(crate) container_name_explicit: bool,
    /// `NodeFacts` 显式提供的容器类型回退。
    pub(crate) facts_container_type: ContainerTypeVal,
    /// `NodeFacts` 显式提供的容器名回退。
    pub(crate) facts_container_names: Option<Arc<str>>,
    /// 本元素自身的外层尺寸容器基数。
    pub(crate) outer_cq_w: Option<FixedPx>,
    /// 本元素自身的外层块轴尺寸容器基数。
    pub(crate) outer_cq_h: Option<FixedPx>,
    /// `NodeFacts` 提供的本元素容器实测尺寸。
    pub(crate) facts_container_size: Option<(FixedPx, FixedPx)>,
    /// `NodeFacts` 显式提供的容器字体度量覆盖。
    pub(crate) facts_container_font: Option<(FixedPx, Option<FixedPx>)>,
    /// 本元素在所属 `ElementTree` 中的节点标识。
    pub(crate) resolved_node_id: Option<NodeId>,
    /// 本条连续已解析祖先链在所属 `ElementTree` 中的最高已解析节点标识。
    pub(crate) resolved_ancestor_root: Option<NodeId>,
    /// 所属 `ElementTree` 快照的单调唯一实例标识。
    pub(crate) resolved_tree_id: Option<u64>,
    /// 本元素属性快照（仅 `FULL_CASCADE` 供 `@container style(... attr(...))` 使用，`CURRENT` 保持 `None`）。
    pub(crate) container_attrs: Option<Arc<BTreeMap<String, String>>>,
    /// 本节点是否在 `CapabilityMatrix::CURRENT` 下求值（指示 `Inherited::from_parent` 跳过 Tier-B 样式容器快照）。
    pub(crate) is_current_profile: bool,
}

impl ComputedStyle {
    pub(crate) fn cssom(&self) -> Option<&CssomExtras> {
        self.cssom.as_deref()
    }

    pub(crate) fn cssom_mut(&mut self) -> &mut CssomExtras {
        self.cssom
            .get_or_insert_with(|| Box::new(CssomExtras::default()))
    }

    pub(crate) fn prop_state(&self) -> Option<&PropagationState> {
        self.propagation.0.as_deref()
    }

    pub(crate) fn prop_state_mut(&mut self) -> &mut PropagationState {
        self.propagation
            .0
            .get_or_insert_with(|| Box::new(PropagationState::default()))
    }

    pub(crate) fn color_css(&self) -> Option<&Arc<str>> {
        self.cssom().and_then(|c| c.color_css.as_ref())
    }

    pub(crate) fn color_system(&self) -> Option<CascadeSystemColor> {
        self.cssom().and_then(|c| c.color_system)
    }

    pub(crate) fn color_exact(&self) -> Option<ExactColor> {
        self.cssom().and_then(|c| c.color_exact)
    }

    pub(crate) fn font_weight_exact(&self) -> Option<MathF64> {
        self.cssom().and_then(|c| c.font_weight_exact)
    }

    pub(crate) fn line_height_exact(&self) -> Option<LineHeightExact> {
        self.cssom().and_then(|c| c.line_height_exact)
    }

    pub(crate) fn computed_text_overrides(
        &self,
    ) -> Option<&Arc<BTreeMap<StandardProperty, Arc<str>>>> {
        self.cssom()
            .and_then(|c| c.computed_text_overrides.as_ref())
    }

    pub(crate) fn set_color_css(&mut self, val: Option<Arc<str>>) {
        if val.is_some() || self.cssom.is_some() {
            self.cssom_mut().color_css = val;
        }
    }

    pub(crate) fn set_color_system(&mut self, val: Option<CascadeSystemColor>) {
        if val.is_some() || self.cssom.is_some() {
            self.cssom_mut().color_system = val;
        }
    }

    pub(crate) fn set_color_exact(&mut self, val: Option<ExactColor>) {
        if val.is_some() || self.cssom.is_some() {
            self.cssom_mut().color_exact = val;
        }
    }

    pub(crate) fn set_font_weight_exact(&mut self, val: Option<MathF64>) {
        if val.is_some() || self.cssom.is_some() {
            self.cssom_mut().font_weight_exact = val;
        }
    }

    pub(crate) fn set_line_height_exact(&mut self, val: Option<LineHeightExact>) {
        if val.is_some() || self.cssom.is_some() {
            self.cssom_mut().line_height_exact = val;
        }
    }

    pub(crate) fn set_legacy_justify_items(&mut self, val: Option<LegacyJustifyItems>) {
        if val.is_some() || self.cssom.is_some() {
            self.cssom_mut().legacy_justify_items = val;
        }
    }

    pub(crate) fn set_unforced_color(&mut self, val: Option<UnforcedColorSnapshot>) {
        if val.is_some() || self.cssom.is_some() {
            self.cssom_mut().unforced_color = val;
        }
    }

    pub(crate) fn set_border_width_unzeroed(&mut self, val: Option<BoxEdges<FixedPx>>) {
        if val.is_some() || self.cssom.is_some() {
            self.cssom_mut().border_width_unzeroed = val;
        }
    }

    pub(crate) fn border_width_unzeroed(&self) -> Option<BoxEdges<FixedPx>> {
        self.cssom().and_then(|c| c.border_width_unzeroed)
    }

    pub(crate) fn written_inherited(&self) -> WrittenProperties {
        self.written_inherited.0.to_written()
    }

    /// 覆写本节点向外传播的已写入继承属性掩码（供 S01 新旧并存桥隔离旧元素 `style:*`）。
    pub fn set_written_inherited(&mut self, written: WrittenProperties) {
        self.written_inherited.0 = CompactInheritedWritten::from_written(written);
    }

    pub(crate) fn collapse_default_cssom(&mut self) {
        if self.cssom.as_deref().is_some_and(CssomExtras::is_default) {
            self.cssom = None;
        }
    }

    /// 在 resolve 收尾时写入供 `Inherited::from_parent` 传播的容器/树/写掩码元数据。
    ///
    /// `is_current` 档位下仅当节点本身或其祖先链涉及容器查询时才装箱 [`PropagationState`]，
    /// 普通节点保持 `propagation = None`（零堆分配）；`written_inherited` 始终内联更新。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finalize_propagation_state(
        &mut self,
        facts: &super::facts::Facts,
        inherited: &super::computed::Inherited,
        outer_cq_w: Option<FixedPx>,
        outer_cq_h: Option<FixedPx>,
        container_type_explicit: bool,
        container_name_explicit: bool,
        written_inherited: WrittenProperties,
        is_current: bool,
    ) {
        self.written_inherited.0 = CompactInheritedWritten::from_written(written_inherited);
        let subject_needs_prop = facts.pseudo_element.is_none()
            && facts.subject().is_some_and(|s| {
                !is_current
                    || s.container_type != super::facts::ContainerTypeFact::Normal
                    || !s.container_names.is_empty()
                    || container_type_explicit
                    || container_name_explicit
                    || self.props.container_type != ContainerTypeVal::Normal
                    || self.props.container_name.is_some()
                    || outer_cq_w.is_some()
                    || outer_cq_h.is_some()
                    || s.container_size.is_some()
                    || s.container_font_size.is_some()
            });
        let has_container_chain = inherited.resolved_containers.iter().next().is_some()
            || inherited.container_fonts.iter().next().is_some()
            || inherited.ancestor_style_containers.iter().next().is_some();
        if !subject_needs_prop && !has_container_chain && self.propagation.0.is_none() {
            return;
        }
        let p = self.prop_state_mut();
        p.is_current_profile = is_current;
        if facts.pseudo_element.is_none()
            && let Some(subject) = facts.subject()
        {
            p.facts_container_type = match subject.container_type {
                super::facts::ContainerTypeFact::Normal => ContainerTypeVal::Normal,
                super::facts::ContainerTypeFact::InlineSize => ContainerTypeVal::InlineSize,
                super::facts::ContainerTypeFact::Size => ContainerTypeVal::Size,
            };
            if !subject.container_names.is_empty() {
                p.facts_container_names = Some(Arc::from(subject.container_names.join(" ")));
            }
            p.container_type_explicit = container_type_explicit;
            p.container_name_explicit = container_name_explicit;
            p.outer_cq_w = outer_cq_w;
            p.outer_cq_h = outer_cq_h;
            p.facts_container_size = subject.container_size;
            p.facts_container_font = subject
                .container_font_size
                .map(|fs| (fs, subject.container_line_height));
            if !is_current && subject.has_effective_attrs() {
                p.container_attrs = Some(Arc::new(subject.snapshot_attrs()));
            }
            if let super::facts::FactsInner::InTree { tree, node } = &facts.inner {
                let tree_id = tree.instance_id();
                let parent_id = tree.parent(*node);
                let contiguous_from_parent = inherited.from_parent
                    && inherited.resolved_tree_id.0 == Some(tree_id)
                    && parent_id.is_some()
                    && inherited.resolved_parent_node_id.0 == parent_id;
                p.resolved_node_id = Some(*node);
                p.resolved_tree_id = Some(tree_id);
                if contiguous_from_parent {
                    p.resolved_ancestor_root = inherited.resolved_ancestor_root.0.or(Some(*node));
                } else {
                    p.resolved_ancestor_root = Some(*node);
                    // 仅在连续承接同一棵树时沿用已解析容器链；跨树快照或部分解析起点清空旧快照条目。
                    p.ancestor_resolved_containers = Default::default();
                }
            }
        }
    }

    /// 将 `mask` 中指定的全部继承标准属性（含继承简写及其对应的稀疏 CSSOM 与根度量传播态）
    /// 还原为 `inherited`（根节点的 `color` 还原为当前配色与 `forced-colors` 策略下的默认前景），
    /// 确保 S01 并存期非继承旧类或孤立旧通道 `style:*` 仅作用于本元素，不经 `Inherited::from_parent`
    /// 泄漏给后代节点。
    pub fn restore_inherited_fields(
        &mut self,
        inherited: &super::computed::Inherited,
        env: &super::facts::Environment,
        mask: WrittenProperties,
    ) {
        let mut mask = mask.inherited_only();
        if mask.is_empty() {
            return;
        }
        use super::property::StandardProperty as P;
        if mask.contains(P::Font) {
            for p in [
                P::FontStyle,
                P::FontVariantCaps,
                P::FontVariantNumeric,
                P::FontWeight,
                P::FontStretch,
                P::FontSize,
                P::LineHeight,
                P::FontFamily,
                P::FontFeatureSettings,
                P::FontVariationSettings,
            ] {
                mask.insert(p);
            }
        }
        if mask.contains(P::ListStyle) {
            for p in [P::ListStyleType, P::ListStylePosition, P::ListStyleImage] {
                mask.insert(p);
            }
        }
        if mask.contains(P::TextWrap) {
            for p in [P::TextWrapMode, P::TextWrapStyle] {
                mask.insert(p);
            }
        }
        if mask.contains(P::WhiteSpace) {
            for p in [P::WhiteSpaceCollapse, P::TextWrapMode] {
                mask.insert(p);
            }
        }

        // 先还原 `forced-color-adjust` 与 `color-scheme`，保证随后还原 `color` 时按最新配色与策略重算。
        if mask.contains(P::ForcedColorAdjust) {
            self.restore_single_inherited_prop(P::ForcedColorAdjust, inherited, env);
        }
        if mask.contains(P::ColorScheme) {
            self.restore_single_inherited_prop(P::ColorScheme, inherited, env);
        }
        for prop in super::written::INHERITED_PROPS {
            if prop.is_shorthand()
                || matches!(prop, P::ForcedColorAdjust | P::ColorScheme)
                || !mask.contains(prop)
            {
                continue;
            }
            self.restore_single_inherited_prop(prop, inherited, env);
        }

        // 根节点孤立 `font-size`/`line-height` 还原后，同步校准传播给后代 `rem`/`rlh` 的根度量。
        if !inherited.from_parent && self.propagation.0.is_some() {
            let restored_lh_px =
                (mask.contains(P::FontSize) || mask.contains(P::LineHeight)).then(|| {
                    super::calc_eval::computed_line_height_px(
                        self.text.line_height,
                        self.line_height_exact(),
                        self.text.font_size.to_f64_px(),
                    )
                });
            if let Some(p) = self.propagation.0.as_deref_mut() {
                if mask.contains(P::FontSize) {
                    p.root_font_size_px = inherited.root_font_size_px;
                }
                if let Some(lh_px) = restored_lh_px {
                    let initial_root_fs_px = inherited
                        .root_font_size_px
                        .map_or_else(|| env.scaled_root_font_size().to_f64_px(), MathF64::to_f64);
                    let initial_root_lh_px = inherited
                        .root_line_height_px
                        .map_or(initial_root_fs_px * 1.2, MathF64::to_f64);
                    if (lh_px - initial_root_lh_px).abs() > 1e-9 {
                        p.root_line_height_px = Some(MathF64::from_f64(lh_px));
                    } else {
                        p.root_line_height_px = inherited.root_line_height_px;
                    }
                }
            }
        }

        self.collapse_default_cssom();
    }

    fn restore_single_inherited_prop(
        &mut self,
        prop: StandardProperty,
        inherited: &super::computed::Inherited,
        env: &super::facts::Environment,
    ) {
        use super::property::StandardProperty as P;
        if let Some(ov) = inherited
            .inherited_text_overrides
            .as_ref()
            .and_then(|m| m.get(&prop))
        {
            self.set_text_override(prop, Arc::clone(ov));
        } else {
            self.clear_text_override(prop);
        }
        if prop != P::Color {
            if let Some(&sys) = inherited
                .inherited_system_colors
                .as_ref()
                .and_then(|m| m.get(&prop))
            {
                self.set_system_color_prop(prop, sys);
            } else {
                self.clear_system_color_prop(prop);
            }
            if let Some(expr) = inherited
                .inherited_current_color_exprs
                .as_ref()
                .and_then(|m| m.get(&prop))
            {
                self.set_current_color_expr(prop, Arc::clone(expr));
            } else {
                self.clear_current_color_expr(prop);
            }
        }

        match prop {
            P::Color => self.restore_inherited_color(inherited, env),
            P::Direction => self.props.direction = inherited.direction,
            P::FontFamily => self.text.font_family = inherited.font_family,
            P::FontSize => self.text.font_size = inherited.font_size,
            P::FontWeight => {
                self.text.font_weight = inherited.font_weight;
                self.set_font_weight_exact(inherited.font_weight_exact);
            }
            P::FontStyle => self.text.font_style = inherited.font_style,
            P::FontStretch => self.text.font_stretch = inherited.font_stretch,
            P::FontVariantCaps => self.text.font_variant_caps = inherited.font_variant_caps,
            P::FontVariantNumeric => {
                self.text.font_variant_numeric = inherited.font_variant_numeric;
            }
            P::FontFeatureSettings => {
                self.props.font_feature_settings = inherited.font_feature_settings.clone();
            }
            P::FontVariationSettings => {
                self.props.font_variation_settings = inherited.font_variation_settings.clone();
            }
            P::LineHeight => {
                self.text.line_height = inherited.line_height;
                self.set_line_height_exact(inherited.line_height_exact);
            }
            P::LetterSpacing => self.text.letter_spacing = inherited.letter_spacing,
            P::WordSpacing => self.text.word_spacing = inherited.word_spacing,
            P::TextAlign => self.text.text_align = inherited.text_align,
            P::TextIndent => self.text.text_indent = inherited.text_indent,
            P::TextTransform => self.text.text_transform = inherited.text_transform,
            P::TextShadow => self.paint.text_shadow = inherited.text_shadow.clone(),
            P::TextWrapMode => self.text.text_wrap_mode = inherited.text_wrap_mode,
            P::TextWrapStyle => self.text.text_wrap_style = inherited.text_wrap_style,
            P::WhiteSpaceCollapse => {
                self.text.white_space_collapse = inherited.white_space_collapse;
            }
            P::WordBreak => self.text.word_break = inherited.word_break,
            P::OverflowWrap => self.text.overflow_wrap = inherited.overflow_wrap,
            P::Hyphens => self.text.hyphens = inherited.hyphens,
            P::TabSize => self.text.tab_size = inherited.tab_size,
            P::WebkitFontSmoothing => self.text.font_smoothing = inherited.font_smoothing,
            P::TextUnderlineOffset => {
                self.text.text_underline_offset = inherited.text_underline_offset;
            }
            P::Visibility => self.layout.visibility = inherited.visibility,
            P::Cursor => self.props.cursor = inherited.cursor,
            P::PointerEvents => self.props.pointer_events = inherited.pointer_events,
            P::ForcedColorAdjust => {
                self.props.forced_color_adjust = inherited.forced_color_adjust;
            }
            P::ColorScheme => {
                self.props.color_scheme = if env.forced_colors == ForcedColorsPref::Active
                    && self.props.forced_color_adjust == ForcedColorAdjust::Auto
                {
                    Some(Arc::from("light dark"))
                } else {
                    inherited.color_scheme.clone()
                };
            }
            P::AccentColor => self.paint.accent_color = inherited.accent_color,
            P::CaretColor => self.paint.caret_color = inherited.caret_color,
            P::Fill => self.paint.fill = inherited.fill,
            P::Stroke => self.paint.stroke = inherited.stroke,
            P::StrokeWidth => self.paint.stroke_width = inherited.stroke_width,
            P::ImageRendering => self.props.image_rendering = inherited.image_rendering,
            P::ScrollbarColor => self.props.scrollbar_color = inherited.scrollbar_color,
            P::ListStyleType => self.props.list_style_type = inherited.list_style_type.clone(),
            P::ListStylePosition => {
                self.props.list_style_position = inherited.list_style_position;
            }
            P::UserSelect | P::WebkitUserSelect => {
                self.props.user_select = inherited.user_select;
            }
            // 仅通过 `computed_text_overrides` 传播或已废弃的供应商前缀继承属性已在入口同步。
            P::CaptionSide
            | P::BorderCollapse
            | P::BorderSpacing
            | P::InterpolateSize
            | P::ListStyleImage
            | P::WebkitHyphens
            | P::MozOsxFontSmoothing => {}
            other => {
                debug_assert!(
                    !other.is_inherited() || other.is_shorthand(),
                    "unhandled inherited standard property: {other:?}"
                );
            }
        }
    }

    fn restore_inherited_color(
        &mut self,
        inherited: &super::computed::Inherited,
        env: &super::facts::Environment,
    ) {
        if !inherited.from_parent {
            let used_scheme = super::resolve_reset::compute_used_color_scheme(
                self.props.color_scheme.as_deref(),
                env.color_scheme,
            );
            let palette = super::resolve_reset::effective_system_colors(env, used_scheme);
            if env.forced_colors == ForcedColorsPref::Active
                && self.props.forced_color_adjust == ForcedColorAdjust::Auto
            {
                let forced = EvaluatedColor::System(
                    CascadeSystemColor::CanvasText,
                    env.system_colors.canvas_text,
                );
                self.text.color = env.system_colors.canvas_text;
                self.set_color_css(None);
                self.set_color_system(Some(CascadeSystemColor::CanvasText));
                self.set_color_exact(Some(forced.to_exact()));
                self.set_unforced_color(Some((palette.canvas_text, None, None, None)));
            } else {
                self.text.color = palette.canvas_text;
                self.set_color_css(None);
                self.set_color_system(None);
                self.set_color_exact(None);
                self.set_unforced_color(None);
            }
            return;
        }
        if env.forced_colors == ForcedColorsPref::Active
            && self.props.forced_color_adjust == ForcedColorAdjust::None
            && let Some((uc, ref ucss, usys, uexact)) = inherited.unforced_color
        {
            self.text.color = uc;
            self.set_color_css(ucss.clone());
            self.set_color_system(usys);
            self.set_color_exact(uexact);
            self.set_unforced_color(None);
            return;
        }
        if env.forced_colors == ForcedColorsPref::Active
            && self.props.forced_color_adjust == ForcedColorAdjust::Auto
            && inherited.color_system.is_none()
        {
            let forced = EvaluatedColor::System(
                CascadeSystemColor::CanvasText,
                env.system_colors.canvas_text,
            );
            self.set_unforced_color(Some((
                inherited.color,
                inherited.color_css.clone(),
                None,
                inherited.color_exact,
            )));
            self.text.color = env.system_colors.canvas_text;
            self.set_color_css(None);
            self.set_color_system(Some(CascadeSystemColor::CanvasText));
            self.set_color_exact(Some(forced.to_exact()));
            return;
        }
        self.text.color = inherited.color;
        self.set_color_css(inherited.color_css.clone());
        self.set_color_system(inherited.color_system);
        self.set_color_exact(inherited.color_exact);
        if env.forced_colors == ForcedColorsPref::Active
            && self.props.forced_color_adjust == ForcedColorAdjust::Auto
        {
            self.set_unforced_color(inherited.unforced_color.clone());
        } else {
            self.set_unforced_color(None);
        }
    }
}

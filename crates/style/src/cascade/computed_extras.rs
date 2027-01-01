//! `ComputedStyle` 热路径解耦装箱结构（ADR-0086 热路径解耦约定）。
//!
//! 将仅用于 CSSOM 文本保真、高对比度未强制回溯与 Tier-B 精确回退的稀疏字段外置到
//! [`CssomExtras`]（`Option<Box<CssomExtras>>`），并将仅供 `Inherited::from_parent` 传播
//! 的树/容器/祖先元数据外置到 [`PropagationState`]（`PropagationCarrier<Option<Box<PropagationState>>>`），
//! 在零破坏 Tier-B 语料等价的前提下大幅缩减 `ComputedStyle` 内联体积并避免 `CURRENT` 热路径
//! 无谓分配。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::clip_path_ir::ClipPathVal;
use super::color_spaces::ExactColor;
use super::computed::{
    AlignVal, BlendModeVal, BuiltinAnimationVal, ComputedStyle, ContainerTypeVal, CustomProps,
    FilterOp, LineHeightExact, RegisteredProps, Transform2dOp, TransformBoxVal, TransitionEasing,
    TransitionPropertyMask, UnforcedColorSnapshot, WillChangeFlags,
};
use super::computed_ancestors::{
    AncestorChain, ContainerFontMetrics, ContainerStyleSnapshot, ResolvedContainerEntry,
};
use super::computed_mask::MaskLayers;
use super::facts::NodeId;
use super::property::{CustomPropId, StandardProperty};
use super::resolve_current_color::CurrentColorTemplate;
use super::types::{BoxEdges, FixedDeg, FixedFactor, FixedMs, FixedPx, LengthPercentage, MathF64};
use super::value::CascadeSystemColor;
use super::written::{CompactInheritedWritten, WrittenProperties};

/// 稀疏继承扩展块：打包仅在容器查询、高对比度未强制回溯、`attr()` 污点或非 sRGB 精确保真时
/// 才非空的 26 项内部字段，使 99.9% 常规元素的 [`Inherited`] 保持 `rare: None`（零分配、单一空检）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InheritedRare {
    pub(crate) color_css: Option<Arc<str>>,
    pub(crate) color_system: Option<CascadeSystemColor>,
    pub(crate) color_exact: Option<ExactColor>,
    pub(crate) font_size_custom_unscaled: Option<Arc<BTreeMap<CustomPropId, String>>>,
    pub(crate) unforced_color: Option<UnforcedColorSnapshot>,
    pub(crate) font_weight_exact: Option<MathF64>,
    pub(crate) line_height_exact: Option<LineHeightExact>,
    pub(crate) inherited_text_overrides: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
    pub(crate) inherited_system_colors: Option<Arc<BTreeMap<StandardProperty, CascadeSystemColor>>>,
    pub(crate) inherited_current_color_exprs:
        Option<Arc<BTreeMap<StandardProperty, CurrentColorTemplate>>>,
    pub(crate) container_fonts: AncestorChain<ContainerFontMetrics>,
    pub(crate) direct_parent_container_metrics: Option<(FixedPx, MathF64)>,
    pub(crate) parent_slot_meta: Option<Arc<ParentSlotMeta>>,
    pub(crate) parent_parent_custom_props: Option<Arc<CustomProps>>,
    pub(crate) parent_parent_slots: Option<Arc<RegisteredProps>>,
    pub(crate) ancestor_style_containers: AncestorChain<ContainerStyleSnapshot>,
    pub(crate) resolved_containers: AncestorChain<ResolvedContainerEntry>,
    pub(crate) parent_is_resolved_container: bool,
    pub(crate) parent_outer_cq_w: Option<FixedPx>,
    pub(crate) parent_outer_cq_h: Option<FixedPx>,
    pub(crate) nearest_inline_cq_w: Option<FixedPx>,
    pub(crate) nearest_block_cq_h: Option<FixedPx>,
    pub(crate) parent_attrs: Option<Arc<BTreeMap<String, String>>>,
    pub(crate) attr_tainted_custom: Option<Arc<BTreeSet<CustomPropId>>>,
    pub(crate) missing_theme_causes: Option<Arc<BTreeMap<CustomPropId, String>>>,
    pub(crate) legacy_justify_items: Option<LegacyJustifyItems>,
    #[cfg(any(not(feature = "runtime-css"), test))]
    pub(crate) static_custom_ast: super::computed::PropagationCarrier<
        Option<Arc<BTreeMap<CustomPropId, zenui_css_ir::value::CssValue>>>,
    >,
}

impl InheritedRare {
    pub(crate) fn is_empty(&self) -> bool {
        self.color_css.is_none()
            && self.color_system.is_none()
            && self.color_exact.is_none()
            && self.font_size_custom_unscaled.is_none()
            && self.unforced_color.is_none()
            && self.font_weight_exact.is_none()
            && self.line_height_exact.is_none()
            && self.inherited_text_overrides.is_none()
            && self.inherited_system_colors.is_none()
            && self.inherited_current_color_exprs.is_none()
            && self.container_fonts.is_empty()
            && self.direct_parent_container_metrics.is_none()
            && self.parent_slot_meta.is_none()
            && self.parent_parent_custom_props.is_none()
            && self.parent_parent_slots.is_none()
            && self.ancestor_style_containers.is_empty()
            && self.resolved_containers.is_empty()
            && !self.parent_is_resolved_container
            && self.parent_outer_cq_w.is_none()
            && self.parent_outer_cq_h.is_none()
            && self.nearest_inline_cq_w.is_none()
            && self.nearest_block_cq_h.is_none()
            && self.parent_attrs.is_none()
            && self.attr_tainted_custom.is_none()
            && self.missing_theme_causes.is_none()
            && self.legacy_justify_items.is_none()
            && {
                #[cfg(any(not(feature = "runtime-css"), test))]
                {
                    self.static_custom_ast.0.is_none()
                }
                #[cfg(not(any(not(feature = "runtime-css"), test)))]
                {
                    true
                }
            }
    }

    pub(crate) fn into_opt_arc(self) -> Option<Arc<Self>> {
        (!self.is_empty()).then(|| Arc::new(self))
    }

    #[inline(never)]
    pub(crate) fn from_parent(
        parent: &ComputedStyle,
        p_cssom: Option<&CssomExtras>,
        p_prop: Option<&PropagationState>,
        custom_props: Option<&Arc<CustomProps>>,
    ) -> Option<Arc<Self>> {
        let font_size_custom_unscaled = p_cssom
            .and_then(|c| c.font_size_custom_unscaled.as_ref())
            .and_then(|map| {
                let cp = custom_props?;
                if map.keys().all(|id| cp.values.contains_key(id)) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<CustomPropId, String> = map
                    .iter()
                    .filter(|(id, _)| cp.values.contains_key(id))
                    .map(|(&id, v)| (id, v.clone()))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let inherited_text_overrides = p_cssom
            .and_then(|c| c.computed_text_overrides.as_ref())
            .and_then(|map| {
                if map.keys().all(|prop| prop.is_inherited()) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<StandardProperty, Arc<str>> = map
                    .iter()
                    .filter(|(prop, _)| prop.is_inherited())
                    .map(|(&prop, v)| (prop, Arc::clone(v)))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let inherited_system_colors = p_cssom
            .and_then(|c| c.system_color_props.as_ref())
            .and_then(|map| {
                if map.keys().all(|prop| prop.is_inherited()) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<StandardProperty, CascadeSystemColor> = map
                    .iter()
                    .filter(|(prop, _)| prop.is_inherited())
                    .map(|(&prop, &v)| (prop, v))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let inherited_current_color_exprs = p_cssom
            .and_then(|c| c.current_color_exprs.as_ref())
            .and_then(|map| {
                if map.keys().all(|prop| prop.is_inherited()) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<StandardProperty, CurrentColorTemplate> = map
                    .iter()
                    .filter(|(prop, _)| prop.is_inherited())
                    .map(|(&prop, v)| (prop, v.clone()))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let container_type_explicit = p_prop.is_some_and(|p| p.container_type_explicit);
        let container_name_explicit = p_prop.is_some_and(|p| p.container_name_explicit);
        let facts_container_type =
            p_prop.map_or(ContainerTypeVal::Normal, |p| p.facts_container_type);
        let facts_container_names = p_prop.and_then(|p| p.facts_container_names.as_ref());
        let outer_cq_w = p_prop.and_then(|p| p.outer_cq_w);
        let outer_cq_h = p_prop.and_then(|p| p.outer_cq_h);
        let facts_container_size = p_prop.and_then(|p| p.facts_container_size);
        let facts_container_font = p_prop.and_then(|p| p.facts_container_font);
        let eff_container_type =
            if container_type_explicit || parent.props.container_type != ContainerTypeVal::Normal {
                parent.props.container_type
            } else {
                facts_container_type
            };
        let eff_container_names = if container_name_explicit {
            parent.props.container_name.clone()
        } else {
            parent
                .props
                .container_name
                .clone()
                .or_else(|| facts_container_names.cloned())
        };
        let line_height_exact = p_cssom.and_then(|c| c.line_height_exact);
        let parent_lh_px = parent.resolved_line_height_px();
        let facts_font_metrics = facts_container_font.map(|(fs, lh_opt)| {
            let lh_px = lh_opt.map_or(fs.to_f64_px() * 1.2, FixedPx::to_f64_px);
            (fs, MathF64::from_f64(lh_px))
        });
        let (entry_font_size, entry_line_height_px) =
            facts_font_metrics.unwrap_or((parent.text.font_size, MathF64::from_f64(parent_lh_px)));
        let base_container_fonts = p_prop
            .map(|p| p.ancestor_container_fonts.clone())
            .unwrap_or_default();
        let container_fonts = if eff_container_type != ContainerTypeVal::Normal {
            base_container_fonts.push(ContainerFontMetrics {
                container_type: eff_container_type,
                names: eff_container_names.clone(),
                font_size: entry_font_size,
                line_height_px: entry_line_height_px,
            })
        } else {
            base_container_fonts
        };
        let parent_is_resolved_container =
            eff_container_type != ContainerTypeVal::Normal || eff_container_names.is_some();
        let is_current_profile = p_prop.is_some_and(|p| p.is_current_profile);
        let direct_parent_container_metrics = if !is_current_profile || parent_is_resolved_container
        {
            facts_font_metrics
        } else {
            None
        };
        let base_resolved_containers = p_prop
            .map(|p| p.ancestor_resolved_containers.clone())
            .unwrap_or_default();
        let resolved_containers = if parent_is_resolved_container {
            base_resolved_containers.push(ResolvedContainerEntry {
                container_type: eff_container_type,
                names: eff_container_names.clone(),
                size: facts_container_size,
                font_size: entry_font_size,
                line_height_px: entry_line_height_px,
                outer_cq_w,
                outer_cq_h,
            })
        } else {
            base_resolved_containers
        };
        let base_style_containers = p_prop
            .map(|p| p.ancestor_style_containers.clone())
            .unwrap_or_default();
        let ancestor_style_containers = if parent_is_resolved_container && !is_current_profile {
            base_style_containers.push(ContainerStyleSnapshot {
                container_type: eff_container_type,
                names: eff_container_names,
                custom_props: custom_props.cloned(),
                slots: parent.slots.clone(),
                parent_custom_props: p_prop.and_then(|p| p.parent_custom_props_snapshot.clone()),
                parent_slots: p_prop.and_then(|p| p.parent_slots_snapshot.clone()),
                has_parent: p_prop.is_some_and(|p| p.has_parent),
                font_size: entry_font_size,
                line_height_px: entry_line_height_px,
                color: parent.text.color,
                color_css: p_cssom.and_then(|c| c.color_css.clone()),
                color_system: p_cssom.and_then(|c| c.color_system),
                color_exact: p_cssom.and_then(|c| c.color_exact),
                color_scheme: parent.props.color_scheme.clone(),
                outer_cq_w,
                outer_cq_h,
                attrs: p_prop.and_then(|p| p.container_attrs.clone()),
            })
        } else {
            base_style_containers
        };
        let nearest_inline_cq_w = if matches!(
            eff_container_type,
            ContainerTypeVal::InlineSize | ContainerTypeVal::Size
        ) {
            facts_container_size.map(|(w, _)| w)
        } else {
            outer_cq_w
        };
        let nearest_block_cq_h = if eff_container_type == ContainerTypeVal::Size {
            facts_container_size.map(|(_, h)| h)
        } else {
            outer_cq_h
        };
        let attr_tainted_custom = p_cssom
            .and_then(|c| c.attr_tainted_custom.as_ref())
            .and_then(|set| {
                let cp = custom_props?;
                if set.iter().all(|id| cp.values.contains_key(id)) {
                    return (!set.is_empty()).then(|| Arc::clone(set));
                }
                let kept: BTreeSet<CustomPropId> = set
                    .iter()
                    .copied()
                    .filter(|id| cp.values.contains_key(id))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let missing_theme_causes = p_cssom
            .and_then(|c| c.missing_theme_causes.as_ref())
            .and_then(|map| {
                let cp = custom_props?;
                if map.keys().all(|id| cp.values.contains_key(id)) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<CustomPropId, String> = map
                    .iter()
                    .filter(|(id, _)| cp.values.contains_key(id))
                    .map(|(&id, cause)| (id, cause.clone()))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        Self {
            color_css: p_cssom.and_then(|c| c.color_css.clone()),
            color_system: p_cssom.and_then(|c| c.color_system),
            color_exact: p_cssom.and_then(|c| c.color_exact),
            font_size_custom_unscaled,
            unforced_color: p_cssom.and_then(|c| c.unforced_color.clone()),
            font_weight_exact: p_cssom.and_then(|c| c.font_weight_exact),
            line_height_exact,
            inherited_text_overrides,
            inherited_system_colors,
            inherited_current_color_exprs,
            container_fonts,
            direct_parent_container_metrics,
            parent_slot_meta: parent
                .slots
                .as_deref()
                .and_then(|s| p_cssom.and_then(|c| ParentSlotMeta::from_parent(s, c))),
            parent_parent_custom_props: p_prop.and_then(|p| p.parent_custom_props_snapshot.clone()),
            parent_parent_slots: p_prop.and_then(|p| p.parent_slots_snapshot.clone()),
            ancestor_style_containers,
            resolved_containers,
            parent_is_resolved_container,
            parent_outer_cq_w: outer_cq_w,
            parent_outer_cq_h: outer_cq_h,
            nearest_inline_cq_w,
            nearest_block_cq_h,
            parent_attrs: p_prop.and_then(|p| p.container_attrs.clone()),
            attr_tainted_custom,
            missing_theme_causes,
            legacy_justify_items: p_cssom.and_then(|c| c.legacy_justify_items),
            #[cfg(any(not(feature = "runtime-css"), test))]
            static_custom_ast: super::computed::PropagationCarrier(
                p_prop.and_then(|p| p.static_custom_ast.clone()),
            ),
        }
        .into_opt_arc()
    }
}

/// `justify-items: legacy <left|center|right>` 的内部可继承对齐状态（不破坏公开 [`AlignVal`] 枚举）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LegacyJustifyItems {
    Left,
    Center,
    Right,
}

impl LegacyJustifyItems {
    pub(crate) const fn to_align_val(self) -> AlignVal {
        match self {
            Self::Left => AlignVal::Left,
            Self::Center => AlignVal::Center,
            Self::Right => AlignVal::Right,
        }
    }

    pub(crate) const fn as_css_str(self) -> &'static str {
        match self {
            Self::Left => "legacy left",
            Self::Center => "legacy center",
            Self::Right => "legacy right",
        }
    }
}

/// 6 个初始计算值为 `currentColor` 的非继承颜色属性位掩码（零堆分配）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct InitialCurrentColorMask(u8);

impl Default for InitialCurrentColorMask {
    fn default() -> Self {
        Self(0b0011_1111)
    }
}

impl InitialCurrentColorMask {
    pub(crate) const fn bit(prop: StandardProperty) -> Option<u8> {
        match prop {
            StandardProperty::BorderTopColor => Some(1 << 0),
            StandardProperty::BorderRightColor => Some(1 << 1),
            StandardProperty::BorderBottomColor => Some(1 << 2),
            StandardProperty::BorderLeftColor => Some(1 << 3),
            StandardProperty::OutlineColor => Some(1 << 4),
            StandardProperty::TextDecorationColor => Some(1 << 5),
            _ => None,
        }
    }

    pub(crate) const fn contains(self, prop: StandardProperty) -> bool {
        match Self::bit(prop) {
            Some(b) => (self.0 & b) != 0,
            None => false,
        }
    }

    pub(crate) fn insert(&mut self, prop: StandardProperty) {
        if let Some(b) = Self::bit(prop) {
            self.0 |= b;
        }
    }

    pub(crate) fn remove(&mut self, prop: StandardProperty) {
        if let Some(b) = Self::bit(prop) {
            self.0 &= !b;
        }
    }
}

/// 变换、滤镜、混合、裁剪与过渡/动画稀疏效果块。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// `transform`
    pub transform: Option<Arc<str>>,
    /// 2D `transform` 的类型化操作列表（保持声明顺序，供渲染器直接求值）。
    pub transform_ops: Option<Arc<[Transform2dOp]>>,
    /// `transform-origin`
    pub transform_origin: Option<(LengthPercentage, LengthPercentage)>,
    /// `transform-box`（CSS 初始值 `view-box`）
    pub transform_box: TransformBoxVal,
    /// `translate`（独立个体变换）
    pub translate: Option<(LengthPercentage, LengthPercentage)>,
    /// `scale`（独立个体缩放）
    pub scale: Option<(FixedFactor, FixedFactor)>,
    /// `rotate`（独立个体旋转）
    pub rotate: Option<FixedDeg>,
    /// `filter`
    pub filter: Option<Arc<str>>,
    /// 类型化 `filter` 操作列表（零帧路径解析，供 Render-Graph 与 damage 直接消费）。
    pub filter_ops: Option<Arc<[FilterOp]>>,
    /// `backdrop-filter`
    pub backdrop_filter: Option<Arc<str>>,
    /// 类型化 `backdrop-filter` 操作列表（零帧路径解析，供 Render-Graph 与 damage 直接消费）。
    pub backdrop_filter_ops: Option<Arc<[FilterOp]>>,
    /// 稀疏多图层 CSS `mask-*` 渲染规格（全默认时折叠为 `None`）。
    pub mask: Option<Arc<MaskLayers>>,
    /// `mix-blend-mode`
    pub mix_blend_mode: BlendModeVal,
    /// `clip-path`
    pub clip_path: Option<Arc<str>>,
    /// 类型化 `clip-path`（零帧路径解析，供裁剪与命中直接消费）。
    pub clip_path_val: Option<Arc<ClipPathVal>>,
    /// `will-change`
    pub will_change: Option<Arc<str>>,
    /// `will-change` 的派生层叠/包含块/Backdrop Root 与增量合成提示标志（默认全空）。
    pub will_change_flags: WillChangeFlags,
    /// `transition-property`
    pub transition_property: Option<Arc<str>>,
    /// S01 绘制过渡目标位掩码（默认 [`TransitionPropertyMask::ALL`]）。
    pub transition_property_mask: TransitionPropertyMask,
    /// `transition-duration`
    pub transition_duration: FixedMs,
    /// `transition-timing-function`
    pub transition_timing_function: Option<Arc<str>>,
    /// 类型化三次贝塞尔缓动控制点（`None` 表示默认 `ease`）。
    pub transition_easing: Option<TransitionEasing>,
    /// `transition-delay`
    pub transition_delay: FixedMs,
    /// `animation-name`
    pub animation_name: Option<Arc<str>>,
    /// S01 内置循环动画类型（`None` / `Spin` / `Pulse`）。
    pub builtin_animation: BuiltinAnimationVal,
    /// `animation-duration`
    pub animation_duration: FixedMs,
    /// `animation-timing-function`
    pub animation_timing_function: Option<Arc<str>>,
    /// 类型化动画缓动控制点（`None` 表示默认 `ease`）。
    pub animation_easing: Option<TransitionEasing>,
    /// `animation-delay`
    pub animation_delay: FixedMs,
    /// `animation-iteration-count`
    pub animation_iteration_count: Option<Arc<str>>,
    /// `animation-direction`
    pub animation_direction: Option<Arc<str>>,
    /// `animation-fill-mode`
    pub animation_fill_mode: Option<Arc<str>>,
    /// `animation-play-state`
    pub animation_play_state: Option<Arc<str>>,
    /// S06 多层过渡与关键帧动画的完整类型化配置（默认全初始态时折叠为 `None`）。
    pub motion: Option<Arc<super::motion_ir::MotionStyle>>,
}

/// 直接父级已注册 `@property` 槽位（含 `inherits: false`）伴随元信息快照。
///
/// 仅在父级存在 `slots` 且 `CssomExtras` 含至少一条落在 `slots` 中的伴随元信息时按需分配，
/// 保证 `CURRENT` 无 `@property` 热路径零分配，同时让未传 `parent_style` 的显式 `inherit`
/// 完整保留预去缩放字号、`attr()` 污点与缺失主题令牌根因且不向隐式继承泄漏。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParentSlotMeta {
    pub(crate) font_size_custom_unscaled: Option<Arc<BTreeMap<CustomPropId, String>>>,
    pub(crate) attr_tainted_custom: Option<Arc<BTreeSet<CustomPropId>>>,
    pub(crate) missing_theme_causes: Option<Arc<BTreeMap<CustomPropId, String>>>,
}

impl ParentSlotMeta {
    pub(crate) fn from_parent(slots: &RegisteredProps, cssom: &CssomExtras) -> Option<Arc<Self>> {
        if slots.values.is_empty() {
            return None;
        }
        let font_size_custom_unscaled = cssom.font_size_custom_unscaled.as_ref().and_then(|map| {
            if map.keys().all(|id| slots.values.contains_key(id)) {
                return (!map.is_empty()).then(|| Arc::clone(map));
            }
            let kept: BTreeMap<CustomPropId, String> = map
                .iter()
                .filter(|(id, _)| slots.values.contains_key(id))
                .map(|(&id, v)| (id, v.clone()))
                .collect();
            (!kept.is_empty()).then(|| Arc::new(kept))
        });
        let attr_tainted_custom = cssom.attr_tainted_custom.as_ref().and_then(|set| {
            if set.iter().all(|id| slots.values.contains_key(id)) {
                return (!set.is_empty()).then(|| Arc::clone(set));
            }
            let kept: BTreeSet<CustomPropId> = set
                .iter()
                .copied()
                .filter(|id| slots.values.contains_key(id))
                .collect();
            (!kept.is_empty()).then(|| Arc::new(kept))
        });
        let missing_theme_causes = cssom.missing_theme_causes.as_ref().and_then(|map| {
            if map.keys().all(|id| slots.values.contains_key(id)) {
                return (!map.is_empty()).then(|| Arc::clone(map));
            }
            let kept: BTreeMap<CustomPropId, String> = map
                .iter()
                .filter(|(id, _)| slots.values.contains_key(id))
                .map(|(&id, v)| (id, v.clone()))
                .collect();
            (!kept.is_empty()).then(|| Arc::new(kept))
        });
        if font_size_custom_unscaled.is_none()
            && attr_tainted_custom.is_none()
            && missing_theme_causes.is_none()
        {
            return None;
        }
        Some(Arc::new(Self {
            font_size_custom_unscaled,
            attr_tainted_custom,
            missing_theme_causes,
        }))
    }
}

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
    /// `font-style: oblique <angle>` 显式倾角（百分之一度，0 表示未指定角度）。
    pub(crate) font_oblique_angle_cdeg: i16,
    /// 超出定点范围的无单位/百分比 `line-height` 精确保真值。
    pub(crate) line_height_exact: Option<LineHeightExact>,
    /// 强类型字段无法无损重建规范 CSS 串时的稀疏文本覆盖表。
    pub(crate) computed_text_overrides: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
    /// 非 `color` 颜色属性保留的 CSS Color 4 系统色身份。
    pub(crate) system_color_props: Option<Arc<BTreeMap<StandardProperty, CascadeSystemColor>>>,
    /// 非 `color` 颜色属性保留的符号 `currentColor` 表达式模板。
    pub(crate) current_color_exprs: Option<Arc<BTreeMap<StandardProperty, CurrentColorTemplate>>>,
    /// 携带 `attr()` 污点的自定义属性集合。
    pub(crate) attr_tainted_custom: Option<Arc<BTreeSet<CustomPropId>>>,
    /// 记录与自定义属性关联的缺失主题令牌根因（完整主题为 `None`，热路径零开销）。
    pub(crate) missing_theme_causes: Option<Arc<BTreeMap<CustomPropId, String>>>,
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
            && self.font_oblique_angle_cdeg == 0
            && self.line_height_exact.is_none()
            && self.computed_text_overrides.is_none()
            && self.system_color_props.is_none()
            && self.current_color_exprs.is_none()
            && self.attr_tainted_custom.is_none()
            && self.missing_theme_causes.is_none()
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
    /// 来源纯主题快表缓存单调标识（`0` 表示无纯主题快表基线）。
    pub(crate) theme_cache_id: u64,
    /// 自 `:root` 起已被作者覆写的内置主题变量 192-bit 掩码。
    pub(crate) overridden_theme_vars: super::theme_palette::ThemeVarMask,
    /// 纯静态模式下非内置主题自定义属性的已求值 AST 缓存（供后代零解析继承）。
    #[cfg(any(not(feature = "runtime-css"), test))]
    pub(crate) static_custom_ast:
        Option<Arc<BTreeMap<CustomPropId, zenui_css_ir::value::CssValue>>>,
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

    #[cfg(any(not(feature = "runtime-css"), test))]
    pub(crate) fn static_custom_ast(
        &self,
    ) -> Option<&Arc<BTreeMap<CustomPropId, zenui_css_ir::value::CssValue>>> {
        self.prop_state().and_then(|p| p.static_custom_ast.as_ref())
    }

    pub(crate) fn color_system(&self) -> Option<CascadeSystemColor> {
        self.cssom().and_then(|c| c.color_system)
    }

    pub(crate) fn color_exact(&self) -> Option<ExactColor> {
        self.cssom().and_then(|c| c.color_exact)
    }

    #[cfg(any(test, feature = "cssom-trace"))]
    pub(crate) fn font_weight_exact(&self) -> Option<MathF64> {
        self.cssom().and_then(|c| c.font_weight_exact)
    }

    /// 返回 `font-style: oblique <angle>` 的显式倾角（百分之一度，0 表示未指定角度或非 oblique）。
    pub fn font_oblique_angle_cdeg(&self) -> i16 {
        self.cssom().map_or(0, |c| c.font_oblique_angle_cdeg)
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

    pub(crate) fn set_font_oblique_angle_cdeg(&mut self, val: i16) {
        if val != 0 || self.cssom.is_some() {
            self.cssom_mut().font_oblique_angle_cdeg = val;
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

    pub(crate) fn set_written_inherited(&mut self, written: WrittenProperties) {
        self.written_inherited.0 = CompactInheritedWritten::from_written(written);
    }

    /// 将全默认值的稀疏块（`grid` / `effects` / `cssom`）折叠回 `None`，维持结构 `Eq` 规范态。
    pub fn canonicalize_sparse_blocks(&mut self) {
        super::resolve_reset::canonicalize_sparse_blocks(self);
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
        let self_is_container = self.props.container_type != ContainerTypeVal::Normal
            || self.props.container_name.is_some();
        let ignore_subj_container = facts.ignore_subject_container_facts;
        let subject_needs_prop = facts.pseudo_element.is_none()
            && facts.subject().is_some_and(|s| {
                !is_current
                    || (!ignore_subj_container
                        && (s.container_type != super::facts::ContainerTypeFact::Normal
                            || !s.container_names.is_empty()))
                    || container_type_explicit
                    || container_name_explicit
                    || self_is_container
                    || outer_cq_w.is_some()
                    || outer_cq_h.is_some()
                    || s.container_size.is_some()
                    || s.container_font_size.is_some()
            });
        let has_container_chain = inherited.has_container_chains();
        if !subject_needs_prop && !has_container_chain && self.propagation.0.is_none() {
            return;
        }
        let p = self.prop_state_mut();
        p.is_current_profile = is_current;
        if facts.pseudo_element.is_none()
            && let Some(subject) = facts.subject()
        {
            if !ignore_subj_container {
                p.facts_container_type = match subject.container_type {
                    super::facts::ContainerTypeFact::Normal => ContainerTypeVal::Normal,
                    super::facts::ContainerTypeFact::InlineSize => ContainerTypeVal::InlineSize,
                    super::facts::ContainerTypeFact::Size => ContainerTypeVal::Size,
                };
                if !subject.container_names.is_empty() {
                    p.facts_container_names = Some(Arc::from(subject.container_names.join(" ")));
                }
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
}

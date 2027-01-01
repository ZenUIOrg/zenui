//! `ComputedStyle` → `taffy::Style` + `ResolvedStyle` 零解析类型化桥接层。
//!
//! 仅读取 [`ComputedStyle`] 定点/类型化字段，不解析 CSS 字符串。全部元素走统一级联路径。

use std::sync::Arc;

#[cfg(feature = "css-grid")]
use taffy::prelude::GridAutoFlow as TaffyGridAutoFlow;
use taffy::prelude::{
    Display as TaffyDisplay, FlexDirection, FlexWrap, Position as TaffyPosition, Style,
};
use taffy::style::Direction as TaffyDirection;
use zenui_presentation::SnapshotElement;
use zenui_style::cascade::{
    AspectRatioVal, BlendModeVal, COMPILED_RENDER_CAPS, CapabilityFlags, CascadeDirection,
    ComputedLineHeight, ComputedStyle, ContainerTypeVal, DisplayVal, Environment, FlexDirectionVal,
    FlexWrapVal, Inherited, InlineDecl, MatchDepRecorder, ObjectFitVal, PositionVal, Resolve,
    ResolveError, ResolveInput, ResolveOutput, ScrollbarWidthVal, SheetRef, SpacingVal,
    StandardProperty, StyleSet, ThemeGeneration, Transform2dOp, TransitionEasing,
    TransitionPropertyMask, ViewportUseFlags, WebkitBoxOrientVal, WrittenProperties, ZIndexVal,
};
#[cfg(feature = "css-grid")]
use zenui_style::cascade::{GridAutoFlowVal, GridLinePlacement};
use zenui_style::{Color, ContainerType, Cursor, Direction, ObjectFit, PaintTransform};

use crate::SceneError;
use crate::layout::calc_tree::CalcArena;

pub(super) use super::cascade_bridge_conv::overlay_typography;

use super::cascade_bridge_conv::{
    align_content_to_taffy, align_items_to_taffy, align_self_to_taffy, align_x_from_lp,
    align_y_from_lp, box_sizing_to_taffy, clear_to_taffy, cursor_to_zenui, float_to_taffy,
    justify_content_to_taffy, justify_items_to_taffy, justify_self_to_taffy, lp_to_taffy,
    lpa_to_taffy, overflow_to_zenui, overlay_outline, size_to_lpa, size_to_taffy,
    try_pack_legacy_transform,
};
#[cfg(feature = "css-grid")]
use super::cascade_bridge_conv::{
    grid_areas_to_taffy, grid_entry_to_taffy, grid_line_names_to_taffy, grid_line_to_taffy,
    grid_track_size_to_taffy,
};
use super::cascade_tree::RetainedCascadeTree;
use super::defaults::{intrinsic_components_sheet, preflight_base_sheet};
use super::motion::CascadeTransform;
use super::paint_visuals::{
    PaintVisuals, overlay_borders_and_radii, overlay_remaining_paint_visuals,
};
use super::style::{PaintTransition, ResolvedStyle, Shadow};

/// 一次级联求值并叠加到 `(Style, ResolvedStyle, Cursor)` 的输出。
pub(super) struct CascadeOverlayResult {
    /// 本元素计算样式（零拷贝共享 `Arc`）。
    pub(super) style: Arc<ComputedStyle>,
    /// 本次求值是否存在非继承标准属性通过显式 `inherit` 读取了父节点计算样式。
    pub(super) read_parent_non_inherited: bool,
    /// 本节点写入的全部标准物理属性（含祖先继承），用于多行 `TextInput` 等显式声明判定。
    pub(super) written: WrittenProperties,
    /// 本节点自身显式声明的标准物理属性（不含纯祖先继承，供父子继承动画增量传播剪枝）。
    pub(super) written_explicit: WrittenProperties,
    /// 保留声明顺序与百分比基数的级联 2D 变换（仅当级联实际写入非空变换时为 `Some`）。
    pub(super) cascade_transform: Option<CascadeTransform>,
    /// 稀疏 S03 扩展绘制属性块（常态全默认时为 `None`）。
    pub(super) paint_visuals: Option<Arc<PaintVisuals>>,
    /// 本元素的 CSS `order`（仅 Flex/Grid 容器用于布局与绘制排序）。
    pub(super) order: i32,
    /// 本次级联求值动态读取的视口/DPR 轴标志。
    pub(super) viewport_used: ViewportUseFlags,
}

/// 为该元素运行 [`Resolve::run_with_extra_inline_and_deps`] 并叠加到布局/绘制样式上。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_cascade_overlay(
    cascade: &RetainedCascadeTree,
    cascade_env: &Environment,
    element: &SnapshotElement,
    parent_computed: Option<&ComputedStyle>,
    intrinsic_aspect_ratio: Option<f32>,
    calcs: &mut CalcArena,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
    dep_recorder: Option<&mut MatchDepRecorder>,
) -> Result<Option<CascadeOverlayResult>, SceneError> {
    if !cascade.is_active() {
        return Ok(None);
    }
    let Some(facts) = cascade.facts_for(element.key()) else {
        return Ok(None);
    };
    let inherited = match parent_computed {
        Some(parent) => Inherited::from_parent(parent),
        None => Inherited::root(cascade_env),
    };
    let ephemeral_buf: [(zenui_style::cascade::CustomPropId, &str); 6];
    let ephemeral_slice: &[(zenui_style::cascade::CustomPropId, &str)] =
        if let Some(props) = cascade.overlay_ephemeral_props(element.key()) {
            ephemeral_buf = std::array::from_fn(|i| (props[i].0, props[i].1.as_str()));
            &ephemeral_buf
        } else {
            &[]
        };
    let ancestor_comps = cascade.ancestor_components(element.key());
    let ancestor_utils = cascade.ancestor_utilities(element.key());
    verify_render_capabilities(
        element.id(),
        element.style_set(),
        ancestor_comps,
        ancestor_utils,
        element.inline_decls(),
        cascade_env.theme_vars.required_caps(),
    )?;
    let mut input = ResolveInput::new(
        element.style_set(),
        &facts,
        &inherited,
        cascade_env,
        ThemeGeneration::new(0),
    )
    .with_default_sheets(
        Some(preflight_base_sheet()),
        Some(intrinsic_components_sheet()),
    )
    .with_ancestor_components(ancestor_comps)
    .with_ancestor_utilities(ancestor_utils)
    .with_ephemeral_custom_props(ephemeral_slice);
    if let Some(parent) = parent_computed {
        input = input.with_parent_style(parent);
    }
    let out = Resolve::run_with_extra_inline_and_deps(input, element.inline_decls(), dep_recorder)
        .map_err(|err| map_resolve_error(element.id(), err))?;
    verify_computed_style_capabilities(element.id(), &out.style)?;

    let mut cascade_transform = None;
    let mut paint_visuals = None;
    let mut order = 0;
    let parent_dir = parent_computed.map_or(cascade_env.direction, |p| p.props.direction);
    if !out.written.is_empty() {
        let (tr, pv, ord) = overlay_computed_style(
            &out,
            parent_dir,
            intrinsic_aspect_ratio,
            calcs,
            style,
            resolved,
            declared_cursor,
        );
        cascade_transform = tr;
        paint_visuals = pv;
        order = ord;
    }
    let written = out.written;
    let written_explicit = out.written_explicit.without(out.inherited_forwarded);
    let read_parent_non_inherited = out.read_parent_non_inherited;
    let viewport_used = out.viewport_used;
    Ok(Some(CascadeOverlayResult {
        style: Arc::new(out.style),
        read_parent_non_inherited,
        written,
        written_explicit,
        cascade_transform,
        paint_visuals,
        order,
        viewport_used,
    }))
}

/// Layer-2 级联前 O(1) 渲染能力握手：校验节点自身 [`StyleSet`]（原子缓存）、继承祖先表与动态内联声明
/// 所需的可选能力位是否均已编入 [`COMPILED_RENDER_CAPS`]；缺失时显式 fail-closed。
pub(super) fn verify_render_capabilities(
    node: zenui_presentation::NodeId,
    style_set: StyleSet,
    ancestor_components: &[SheetRef],
    ancestor_utilities: &[SheetRef],
    inline_decls: &[InlineDecl],
    theme_caps: CapabilityFlags,
) -> Result<(), SceneError> {
    if COMPILED_RENDER_CAPS.bits() == CapabilityFlags::ALL_KNOWN_MASK {
        return Ok(());
    }
    let mut caps = style_set
        .try_required_caps()
        .map_err(|err| SceneError::Layout {
            message: format!("style sheet hydration failed for node {node:?}: {err}"),
        })?
        .union(theme_caps);
    for sheet in ancestor_components.iter().chain(ancestor_utilities.iter()) {
        let compiled = sheet
            .sheet()
            .try_compiled_ref()
            .map_err(|err| SceneError::Layout {
                message: format!("ancestor style sheet hydration failed for node {node:?}: {err}"),
            })?;
        if let Some(compiled) = compiled {
            caps = caps.union(compiled.required_caps());
        }
    }
    for &decl in inline_decls {
        caps = caps.union(decl.required_caps());
    }
    if let Some((capability, feature)) = caps.first_missing_feature(COMPILED_RENDER_CAPS) {
        return Err(SceneError::UnsupportedCapability {
            node,
            capability,
            feature,
        });
    }
    Ok(())
}

/// Layer-2 级联后闭默认复核：捕获经 `var(--*)` 或主题自定义变量间接解析出的已禁用渲染能力，
/// 确保 `minimal` / 自定义子集构建绝不静默降级或触发渲染器未编入分支。
#[allow(unused_variables)]
pub(super) fn verify_computed_style_capabilities(
    node: zenui_presentation::NodeId,
    style: &ComputedStyle,
) -> Result<(), SceneError> {
    if COMPILED_RENDER_CAPS.bits() == CapabilityFlags::ALL_KNOWN_MASK {
        return Ok(());
    }
    #[cfg(not(feature = "css-grid"))]
    {
        if matches!(
            style.layout.display,
            DisplayVal::Grid | DisplayVal::InlineGrid
        ) {
            return Err(SceneError::UnsupportedCapability {
                node,
                capability: "CSS Grid layout",
                feature: "css-grid",
            });
        }
    }
    #[cfg(not(feature = "gradients"))]
    {
        if style
            .paint
            .background_layers()
            .and_then(|l| l.images.as_deref())
            .is_some_and(|imgs| {
                imgs.iter()
                    .any(|img| !matches!(img, zenui_style::cascade::BackgroundImageLayer::None))
            })
        {
            return Err(SceneError::UnsupportedCapability {
                node,
                capability: "CSS gradients",
                feature: "gradients",
            });
        }
    }
    #[cfg(not(feature = "dashed-borders"))]
    {
        use zenui_style::cascade::BorderStyleVal as BS;
        let is_dashed = |s: BS| matches!(s, BS::Dashed | BS::Dotted | BS::Double);
        let bs = style.paint.border_style;
        if is_dashed(bs.top)
            || is_dashed(bs.right)
            || is_dashed(bs.bottom)
            || is_dashed(bs.left)
            || is_dashed(style.paint.outline_style)
        {
            return Err(SceneError::UnsupportedCapability {
                node,
                capability: "dashed/dotted/double borders",
                feature: "dashed-borders",
            });
        }
    }
    #[cfg(not(feature = "shadows"))]
    {
        if style
            .paint
            .box_shadow
            .as_deref()
            .is_some_and(|s| !s.is_empty())
            || style
                .paint
                .text_shadow
                .as_deref()
                .is_some_and(|s| !s.is_empty())
        {
            return Err(SceneError::UnsupportedCapability {
                node,
                capability: "box-shadow / text-shadow",
                feature: "shadows",
            });
        }
    }
    #[cfg(not(feature = "effects"))]
    {
        let has_bg_blend = style
            .paint
            .background_blend_modes_typed()
            .iter()
            .any(|&m| m != BlendModeVal::Normal);
        let has_eff = style.effects.as_deref().is_some_and(|e| {
            e.filter_ops.as_deref().is_some_and(|v| !v.is_empty())
                || e.backdrop_filter_ops
                    .as_deref()
                    .is_some_and(|v| !v.is_empty())
                || e.clip_path_val.is_some()
                || e.mix_blend_mode != BlendModeVal::Normal
                || e.mask.is_some()
        });
        if has_bg_blend || has_eff {
            return Err(SceneError::UnsupportedCapability {
                node,
                capability: "filters, backdrop-filter, blend modes, clip-path and masks",
                feature: "effects",
            });
        }
    }
    #[cfg(not(feature = "motion"))]
    {
        let has_motion = style.effects.as_deref().is_some_and(|e| {
            (e.transition_duration.millis() > 0
                && e.transition_property_mask != TransitionPropertyMask::NONE)
                || e.motion
                    .as_deref()
                    .is_some_and(|m| m.has_any_animation() || m.has_any_transition())
        });
        if has_motion {
            return Err(SceneError::UnsupportedCapability {
                node,
                capability: "CSS transitions, animations and @keyframes",
                feature: "motion",
            });
        }
    }
    Ok(())
}

/// 判断标准属性 `prop` 是否由本次级联输出写入。
#[inline]
pub(super) fn should_apply(out: &ResolveOutput, prop: StandardProperty) -> bool {
    out.written.contains(prop)
}

/// 将级联 [`ResolveError`] 统一映射为场景构建期 [`SceneError`]（源元素与伪元素共用）。
pub(super) fn map_resolve_error(node: zenui_presentation::NodeId, err: ResolveError) -> SceneError {
    match err {
        ResolveError::MissingThemeToken { ref name } => {
            if let Some(token) = zenui_style::theme::color_token_from_css_var(name) {
                SceneError::MissingStyleToken {
                    node,
                    token: zenui_style::token::TokenId::Color(token),
                }
            } else {
                SceneError::Layout {
                    message: format!("style cascade failed for node {node:?}: {err}"),
                }
            }
        }
        ResolveError::UnknownFontFamily { family } => {
            SceneError::UnknownFontFamily { node, family }
        }
        ResolveError::UnsupportedRenderCapability {
            capability,
            feature,
        } => SceneError::UnsupportedCapability {
            node,
            capability,
            feature,
        },
        other => SceneError::Layout {
            message: format!("style cascade failed for node {node:?}: {other}"),
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn overlay_computed_style(
    out: &ResolveOutput,
    parent_dir: CascadeDirection,
    intrinsic_aspect_ratio: Option<f32>,
    calcs: &mut CalcArena,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
) -> (Option<CascadeTransform>, Option<Arc<PaintVisuals>>, i32) {
    let computed = &out.style;

    let order = overlay_layout(
        out,
        parent_dir,
        intrinsic_aspect_ratio,
        false,
        calcs,
        style,
        resolved,
    );
    let mut vis = PaintVisuals::default();
    overlay_borders_and_paint(out, false, style, resolved, &mut vis);
    overlay_typography(out, resolved);
    let cascade_transform = overlay_effects_and_misc(out, resolved, declared_cursor);
    overlay_remaining_paint_visuals(out, &mut vis);
    let paint_visuals = (!vis.is_default()).then(|| Arc::new(vis));

    // 显式容器声明同步到 `ResolvedStyle.container`，驱动 `@container` 第二次布局测量。
    if should_apply(out, StandardProperty::ContainerType) {
        resolved.container = match computed.props.container_type {
            ContainerTypeVal::Normal => None,
            ContainerTypeVal::InlineSize => Some(ContainerType::InlineSize),
            ContainerTypeVal::Size => Some(ContainerType::Size),
        };
    }
    (cascade_transform, paint_visuals, order)
}

/// 将单帧插值后的 [`ComputedStyle`] 经同一单源桥接函数叠加到目标 `(Style, ResolvedStyle, PaintVisuals)` 上，
/// 保留未参与动画的 `PaintVisuals` 字段（渐变、伪元素文本覆写等），消除第二份样式转换副本。
#[cfg_attr(not(feature = "motion"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(super) fn overlay_animated_computed_style(
    animated: &ComputedStyle,
    mut diff_written: WrittenProperties,
    parent_dir: CascadeDirection,
    intrinsic_aspect_ratio: Option<f32>,
    base_paint_visuals: Option<&PaintVisuals>,
    base_cascade_transform: Option<&CascadeTransform>,
    base_order: i32,
    calcs: &mut CalcArena,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
) -> (Option<CascadeTransform>, Option<Arc<PaintVisuals>>, i32) {
    let touches_transform = diff_written.contains(StandardProperty::Transform)
        || diff_written.contains(StandardProperty::Translate)
        || diff_written.contains(StandardProperty::Scale)
        || diff_written.contains(StandardProperty::Rotate);
    if touches_transform {
        diff_written.insert(StandardProperty::Transform);
        diff_written.insert(StandardProperty::Translate);
        diff_written.insert(StandardProperty::Scale);
        diff_written.insert(StandardProperty::Rotate);
    }
    if diff_written.contains(StandardProperty::FontSize) {
        if matches!(animated.text.line_height, ComputedLineHeight::Px(_)) {
            diff_written.insert(StandardProperty::LineHeight);
        }
        if matches!(
            animated.text.letter_spacing,
            SpacingVal::Px(_) | SpacingVal::Calc(_)
        ) {
            diff_written.insert(StandardProperty::LetterSpacing);
        }
    }
    if diff_written.contains(StandardProperty::Display)
        || diff_written.contains(StandardProperty::FlexDirection)
    {
        diff_written.insert(StandardProperty::JustifyContent);
    }
    let out = ResolveOutput::for_animation_overlay(animated.clone(), diff_written);
    let order = if diff_written.contains(StandardProperty::Order) {
        overlay_layout(
            &out,
            parent_dir,
            intrinsic_aspect_ratio,
            true,
            calcs,
            style,
            resolved,
        )
    } else {
        let _ = overlay_layout(
            &out,
            parent_dir,
            intrinsic_aspect_ratio,
            true,
            calcs,
            style,
            resolved,
        );
        base_order
    };
    let mut vis = base_paint_visuals.cloned().unwrap_or_default();
    overlay_borders_and_paint(&out, true, style, resolved, &mut vis);
    overlay_typography(&out, resolved);
    let new_tr = overlay_effects_and_misc(&out, resolved, declared_cursor);
    overlay_remaining_paint_visuals(&out, &mut vis);
    let cascade_transform = if touches_transform {
        new_tr
    } else {
        base_cascade_transform.cloned()
    };
    let paint_visuals = (!vis.is_default()).then(|| Arc::new(vis));
    (cascade_transform, paint_visuals, order)
}

/// 判定 `display: -webkit-box` 是否在本次级联求值中激活。
pub(super) fn webkit_box_active(out: &ResolveOutput) -> bool {
    out.style.display_webkit_box
        && out.style.layout.display == DisplayVal::FlowRoot
        && should_apply(out, StandardProperty::Display)
}

#[allow(clippy::too_many_arguments)]
fn overlay_layout(
    out: &ResolveOutput,
    parent_dir: CascadeDirection,
    intrinsic_aspect_ratio: Option<f32>,
    is_animation_overlay: bool,
    calcs: &mut CalcArena,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
) -> i32 {
    let l = &out.style.layout;
    let dir = out.style.props.direction;

    if should_apply(out, StandardProperty::Direction) {
        match dir {
            CascadeDirection::Ltr => {
                style.direction = TaffyDirection::Ltr;
                resolved.direction = Direction::Ltr;
            }
            CascadeDirection::Rtl => {
                style.direction = TaffyDirection::Rtl;
                resolved.direction = Direction::Rtl;
            }
        }
    }
    if should_apply(out, StandardProperty::BoxSizing) {
        style.box_sizing = box_sizing_to_taffy(l.box_sizing);
    }
    if should_apply(out, StandardProperty::Visibility) {
        resolved.visibility = l.visibility;
    }
    let display_applies = should_apply(out, StandardProperty::Display);
    let webkit_box =
        display_applies && out.style.display_webkit_box && l.display == DisplayVal::FlowRoot;
    if display_applies {
        if webkit_box {
            match out.style.webkit_box_orient {
                WebkitBoxOrientVal::Horizontal | WebkitBoxOrientVal::InlineAxis => {
                    style.display = TaffyDisplay::Flex;
                    style.flex_direction = FlexDirection::Row;
                }
                WebkitBoxOrientVal::Vertical | WebkitBoxOrientVal::BlockAxis => {
                    style.display = TaffyDisplay::FlowRoot;
                }
            }
        } else {
            style.display = match l.display {
                DisplayVal::None => TaffyDisplay::None,
                DisplayVal::Flex | DisplayVal::InlineFlex => TaffyDisplay::Flex,
                #[cfg(feature = "css-grid")]
                DisplayVal::Grid | DisplayVal::InlineGrid => TaffyDisplay::Grid,
                DisplayVal::FlowRoot => TaffyDisplay::FlowRoot,
                _ => TaffyDisplay::Block,
            };
            if !is_animation_overlay
                && matches!(l.display, DisplayVal::Flex | DisplayVal::InlineFlex)
                && !out.written.contains(StandardProperty::FlexDirection)
            {
                style.flex_direction = FlexDirection::Row;
            }
        }
    }
    if should_apply(out, StandardProperty::Position) {
        style.position = match l.position {
            PositionVal::Fixed => TaffyPosition::Fixed,
            PositionVal::Absolute => TaffyPosition::Absolute,
            PositionVal::Relative | PositionVal::Sticky => TaffyPosition::Relative,
            PositionVal::Static => TaffyPosition::Static,
        };
    }
    if should_apply(out, StandardProperty::Float) {
        style.float = float_to_taffy(l.float, parent_dir);
    }
    if should_apply(out, StandardProperty::Clear) {
        style.clear = clear_to_taffy(l.clear, parent_dir);
    }
    if should_apply(out, StandardProperty::Top) {
        style.inset.top = lpa_to_taffy(l.insets.top, calcs);
    }
    if should_apply(out, StandardProperty::Right) {
        style.inset.right = lpa_to_taffy(l.insets.right, calcs);
    }
    if should_apply(out, StandardProperty::Bottom) {
        style.inset.bottom = lpa_to_taffy(l.insets.bottom, calcs);
    }
    if should_apply(out, StandardProperty::Left) {
        style.inset.left = lpa_to_taffy(l.insets.left, calcs);
    }
    if should_apply(out, StandardProperty::Width) {
        style.size.width = size_to_taffy(l.width, calcs);
    }
    if should_apply(out, StandardProperty::Height) {
        style.size.height = size_to_taffy(l.height, calcs);
    }
    if should_apply(out, StandardProperty::MinWidth) {
        style.min_size.width = size_to_lpa(l.min_width, calcs);
    }
    if should_apply(out, StandardProperty::MaxWidth) {
        style.max_size.width = size_to_lpa(l.max_width, calcs);
    }
    if should_apply(out, StandardProperty::MinHeight) {
        style.min_size.height = size_to_lpa(l.min_height, calcs);
    }
    if should_apply(out, StandardProperty::MaxHeight) {
        style.max_size.height = size_to_lpa(l.max_height, calcs);
    }
    if should_apply(out, StandardProperty::AspectRatio) {
        style.aspect_ratio = match l.aspect_ratio {
            AspectRatioVal::Auto => None,
            AspectRatioVal::Ratio(n, d) => {
                let denom = d.to_f32();
                (denom > 0.0).then_some(n.to_f32() / denom)
            }
            AspectRatioVal::AutoRatio(n, d) => {
                let suppressed =
                    out.style.props.contain.size() || out.style.props.contain.inline_size();
                let natural = (!suppressed).then_some(intrinsic_aspect_ratio).flatten();
                natural.or_else(|| {
                    let denom = d.to_f32();
                    (denom > 0.0).then_some(n.to_f32() / denom)
                })
            }
        };
    }
    if should_apply(out, StandardProperty::PaddingTop) {
        style.padding.top = lp_to_taffy(l.padding.top, calcs);
    }
    if should_apply(out, StandardProperty::PaddingRight) {
        style.padding.right = lp_to_taffy(l.padding.right, calcs);
    }
    if should_apply(out, StandardProperty::PaddingBottom) {
        style.padding.bottom = lp_to_taffy(l.padding.bottom, calcs);
    }
    if should_apply(out, StandardProperty::PaddingLeft) {
        style.padding.left = lp_to_taffy(l.padding.left, calcs);
    }
    if should_apply(out, StandardProperty::MarginTop) {
        style.margin.top = lpa_to_taffy(l.margin.top, calcs);
    }
    if should_apply(out, StandardProperty::MarginRight) {
        style.margin.right = lpa_to_taffy(l.margin.right, calcs);
    }
    if should_apply(out, StandardProperty::MarginBottom) {
        style.margin.bottom = lpa_to_taffy(l.margin.bottom, calcs);
    }
    if should_apply(out, StandardProperty::MarginLeft) {
        style.margin.left = lpa_to_taffy(l.margin.left, calcs);
    }
    if !webkit_box && should_apply(out, StandardProperty::FlexDirection) {
        style.flex_direction = match l.flex_direction {
            FlexDirectionVal::Row => FlexDirection::Row,
            FlexDirectionVal::RowReverse => FlexDirection::RowReverse,
            FlexDirectionVal::Column => FlexDirection::Column,
            FlexDirectionVal::ColumnReverse => FlexDirection::ColumnReverse,
        };
    }
    if should_apply(out, StandardProperty::FlexWrap) {
        style.flex_wrap = match l.flex_wrap {
            FlexWrapVal::Nowrap => FlexWrap::NoWrap,
            FlexWrapVal::Wrap => FlexWrap::Wrap,
            FlexWrapVal::WrapReverse => FlexWrap::WrapReverse,
        };
    }
    if should_apply(out, StandardProperty::FlexGrow) {
        style.flex_grow = l.flex_grow.to_f32().max(0.0);
    }
    if should_apply(out, StandardProperty::FlexShrink) {
        style.flex_shrink = l.flex_shrink.to_f32().max(0.0);
    }
    if should_apply(out, StandardProperty::FlexBasis) {
        style.flex_basis = size_to_taffy(l.flex_basis, calcs);
    }
    if should_apply(out, StandardProperty::AlignItems) {
        style.align_items = align_items_to_taffy(l.align_items);
    }
    if should_apply(out, StandardProperty::AlignSelf) {
        style.align_self = align_self_to_taffy(l.align_self);
    }
    if should_apply(out, StandardProperty::AlignContent) {
        style.align_content = align_content_to_taffy(l.align_content);
    }
    if should_apply(out, StandardProperty::JustifyContent) {
        let vertical_main_axis = style.display == TaffyDisplay::Flex
            && matches!(
                style.flex_direction,
                FlexDirection::Column | FlexDirection::ColumnReverse
            );
        style.justify_content =
            justify_content_to_taffy(l.justify_content, dir, vertical_main_axis);
    }
    if should_apply(out, StandardProperty::JustifyItems) {
        style.justify_items = justify_items_to_taffy(l.justify_items, dir);
    }
    if should_apply(out, StandardProperty::JustifySelf) {
        style.justify_self = justify_self_to_taffy(l.justify_self, parent_dir);
    }
    if should_apply(out, StandardProperty::RowGap) {
        style.gap.height = lp_to_taffy(l.row_gap.to_length_percentage(), calcs);
    }
    if should_apply(out, StandardProperty::ColumnGap) {
        style.gap.width = lp_to_taffy(l.column_gap.to_length_percentage(), calcs);
    }
    #[cfg(feature = "css-grid")]
    {
        if should_apply(out, StandardProperty::GridAutoFlow) {
            style.grid_auto_flow = match l.grid_auto_flow {
                GridAutoFlowVal::Row => TaffyGridAutoFlow::Row,
                GridAutoFlowVal::Column => TaffyGridAutoFlow::Column,
                GridAutoFlowVal::RowDense => TaffyGridAutoFlow::RowDense,
                GridAutoFlowVal::ColumnDense => TaffyGridAutoFlow::ColumnDense,
            };
        }
        let grid = out.style.grid.as_deref();
        if should_apply(out, StandardProperty::GridTemplateColumns) {
            style.grid_template_columns = grid
                .and_then(|g| g.template_columns_typed.as_deref())
                .map(|entries| {
                    entries
                        .iter()
                        .map(|e| grid_entry_to_taffy(e, calcs))
                        .collect()
                })
                .unwrap_or_default();
            style.grid_template_column_names = grid
                .and_then(|g| g.template_column_names_typed.as_ref())
                .map(grid_line_names_to_taffy)
                .unwrap_or_default();
        }
        if should_apply(out, StandardProperty::GridTemplateRows) {
            style.grid_template_rows = grid
                .and_then(|g| g.template_rows_typed.as_deref())
                .map(|entries| {
                    entries
                        .iter()
                        .map(|e| grid_entry_to_taffy(e, calcs))
                        .collect()
                })
                .unwrap_or_default();
            style.grid_template_row_names = grid
                .and_then(|g| g.template_row_names_typed.as_ref())
                .map(grid_line_names_to_taffy)
                .unwrap_or_default();
        }
        if should_apply(out, StandardProperty::GridTemplateAreas) {
            style.grid_template_areas = grid
                .and_then(|g| g.template_areas_typed.as_deref())
                .map(grid_areas_to_taffy);
        }
        if should_apply(out, StandardProperty::GridAutoColumns) {
            style.grid_auto_columns = grid
                .and_then(|g| g.auto_columns_typed.as_deref())
                .map(|tracks| {
                    tracks
                        .iter()
                        .map(|t| grid_track_size_to_taffy(*t, calcs))
                        .collect()
                })
                .unwrap_or_default();
        }
        if should_apply(out, StandardProperty::GridAutoRows) {
            style.grid_auto_rows = grid
                .and_then(|g| g.auto_rows_typed.as_deref())
                .map(|tracks| {
                    tracks
                        .iter()
                        .map(|t| grid_track_size_to_taffy(*t, calcs))
                        .collect()
                })
                .unwrap_or_default();
        }
        let default_line = GridLinePlacement::Auto;
        if should_apply(out, StandardProperty::GridColumnStart) {
            style.grid_column.start =
                grid_line_to_taffy(grid.map_or(&default_line, |g| &g.column_start_typed));
        }
        if should_apply(out, StandardProperty::GridColumnEnd) {
            style.grid_column.end =
                grid_line_to_taffy(grid.map_or(&default_line, |g| &g.column_end_typed));
        }
        if should_apply(out, StandardProperty::GridRowStart) {
            style.grid_row.start =
                grid_line_to_taffy(grid.map_or(&default_line, |g| &g.row_start_typed));
        }
        if should_apply(out, StandardProperty::GridRowEnd) {
            style.grid_row.end =
                grid_line_to_taffy(grid.map_or(&default_line, |g| &g.row_end_typed));
        }
    }
    if should_apply(out, StandardProperty::Order) {
        l.order
    } else {
        0
    }
}

fn overlay_borders_and_paint(
    out: &ResolveOutput,
    is_animation_overlay: bool,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    vis: &mut PaintVisuals,
) {
    let l = &out.style.layout;
    let p = &out.style.paint;

    if should_apply(out, StandardProperty::BackgroundColor) {
        resolved.background = Some(Color::Literal(p.background_color.0));
    }
    let color_applies = should_apply(out, StandardProperty::Color);
    if color_applies {
        resolved.text_color = Some(Color::Literal(out.style.text.color.0));
    }

    overlay_borders_and_radii(
        out,
        is_animation_overlay,
        color_applies,
        style,
        resolved,
        vis,
    );

    overlay_outline(out, is_animation_overlay, color_applies, resolved);
    if should_apply(out, StandardProperty::OutlineOffset) {
        resolved.outline_offset = p.outline_offset.to_f32_px();
    }
    if should_apply(out, StandardProperty::Opacity) {
        resolved.opacity = p.opacity.to_f32().clamp(0.0, 1.0);
    }
    if should_apply(out, StandardProperty::ZIndex) {
        resolved.z_index = match l.z_index {
            ZIndexVal::Auto => None,
            ZIndexVal::Integer(n) => Some(n),
        };
    }
    if should_apply(out, StandardProperty::Isolation) {
        resolved.isolation = l.isolation;
    }
    if should_apply(out, StandardProperty::PointerEvents) {
        resolved.pointer_events = out.style.props.pointer_events;
    }
    if should_apply(out, StandardProperty::UserSelect) {
        resolved.user_select = out.style.props.user_select;
    }
    if should_apply(out, StandardProperty::OverflowX) {
        resolved.overflow_x = overflow_to_zenui(l.overflow_x);
    }
    if should_apply(out, StandardProperty::OverflowY) {
        resolved.overflow_y = overflow_to_zenui(l.overflow_y);
    }
    if should_apply(out, StandardProperty::ScrollbarWidth) {
        resolved.scrollbar_width = match out.style.props.scrollbar_width {
            ScrollbarWidthVal::Auto => None,
            ScrollbarWidthVal::Thin => Some(6.0),
            ScrollbarWidthVal::None => Some(0.0),
        };
    }
    if should_apply(out, StandardProperty::BoxShadow) {
        resolved.shadow = p.box_shadow.as_deref().and_then(|layers| {
            layers
                .iter()
                .find(|layer| !layer.inset && layer.color.0[3] > 0)
                .map(|layer| {
                    Shadow::new(
                        layer.offset_x.to_f32_px(),
                        layer.offset_y.to_f32_px(),
                        layer.blur_radius.to_f32_px().max(0.0),
                        layer.spread_radius.to_f32_px(),
                        layer.color.0,
                    )
                })
        });
    }
    if should_apply(out, StandardProperty::StrokeWidth) {
        resolved.icon_stroke = p.stroke_width.resolve_px(24.0).max(0.0);
    }
    if should_apply(out, StandardProperty::ObjectFit) {
        resolved.object_fit = match p.object_fit {
            ObjectFitVal::Contain => ObjectFit::Contain,
            ObjectFitVal::Cover => ObjectFit::Cover,
            ObjectFitVal::Fill => ObjectFit::Fill,
            ObjectFitVal::None => ObjectFit::None,
            ObjectFitVal::ScaleDown => ObjectFit::ScaleDown,
        };
    }
    if should_apply(out, StandardProperty::ObjectPosition) {
        let pos = p.object_position_val;
        resolved.image_align_x = align_x_from_lp(pos.x);
        resolved.image_align_y = align_y_from_lp(pos.y);
    }
}

fn overlay_effects_and_misc(
    out: &ResolveOutput,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
) -> Option<CascadeTransform> {
    if should_apply(out, StandardProperty::Cursor) {
        *declared_cursor = cursor_to_zenui(out.style.props.cursor);
    }
    let effects = out.style.effects.as_deref();
    if should_apply(out, StandardProperty::Contain) {
        resolved.contain = out.style.props.contain;
    }
    if should_apply(out, StandardProperty::WillChange) {
        resolved.will_change = effects.map_or(zenui_style::cascade::WillChangeFlags::EMPTY, |e| {
            e.will_change_flags
        });
    }
    if should_apply(out, StandardProperty::MixBlendMode) {
        resolved.mix_blend_mode = effects.map_or(BlendModeVal::Normal, |e| e.mix_blend_mode);
    }
    if should_apply(out, StandardProperty::Filter) {
        resolved.has_declared_filter = effects
            .and_then(|e| e.filter_ops.as_deref())
            .is_some_and(|ops| !ops.is_empty());
    }
    if should_apply(out, StandardProperty::BackdropFilter) {
        resolved.has_declared_backdrop_filter = effects
            .and_then(|e| e.backdrop_filter_ops.as_deref())
            .is_some_and(|ops| !ops.is_empty());
    }
    if should_apply(out, StandardProperty::MaskImage) {
        resolved.has_declared_mask = effects
            .and_then(|e| e.mask.as_deref())
            .is_some_and(zenui_style::cascade::MaskLayers::has_active_mask);
    }
    let mut cascade_transform = None;
    let apply_tr = should_apply(out, StandardProperty::Transform);
    let apply_tl = should_apply(out, StandardProperty::Translate);
    let apply_rt = should_apply(out, StandardProperty::Rotate);
    let apply_sc = should_apply(out, StandardProperty::Scale);
    if apply_tr || apply_tl || apply_rt || apply_sc {
        // CSS Transforms 2 组合顺序：`translate` → `rotate` → `scale` → `transform` 声明列。
        let mut ops: Vec<Transform2dOp> = Vec::new();
        if let Some(effects) = effects {
            if apply_tl && let Some((lx, ly)) = effects.translate {
                ops.push(Transform2dOp::Translate(lx, ly));
            }
            if apply_rt && let Some(deg) = effects.rotate {
                ops.push(Transform2dOp::Rotate(deg));
            }
            if apply_sc && let Some((fx, fy)) = effects.scale {
                ops.push(Transform2dOp::Scale(fx, fy));
            }
            if apply_tr && let Some(list) = effects.transform_ops.as_deref() {
                ops.extend_from_slice(list);
            }
        }
        if ops.is_empty() {
            resolved.transform = PaintTransform::IDENTITY;
            resolved.has_declared_transform = false;
        } else {
            resolved.transform =
                try_pack_legacy_transform(&ops).unwrap_or(PaintTransform::IDENTITY);
            resolved.has_declared_transform = true;
            cascade_transform = Some(CascadeTransform::new(Arc::from(ops.into_boxed_slice())));
        }
    } else if resolved.has_declared_transform || !resolved.transform.is_identity() {
        resolved.has_declared_transform = true;
    }
    let apply_dur = should_apply(out, StandardProperty::TransitionDuration);
    let apply_tf = should_apply(out, StandardProperty::TransitionTimingFunction);
    let apply_prop = should_apply(out, StandardProperty::TransitionProperty);
    if apply_dur || apply_tf || apply_prop {
        let prev = resolved.transition;
        let duration_ms = if apply_dur {
            effects.map_or(0, |e| e.transition_duration.millis().max(0) as u32)
        } else {
            prev.map_or(0, PaintTransition::duration_millis)
        };
        let mask = if apply_prop {
            effects.map_or(TransitionPropertyMask::ALL, |e| e.transition_property_mask)
        } else {
            prev.map_or(TransitionPropertyMask::ALL, PaintTransition::properties)
        };
        let easing = if apply_tf {
            effects
                .and_then(|e| e.transition_easing)
                .unwrap_or(TransitionEasing::EASE)
        } else {
            prev.map_or(TransitionEasing::EASE, PaintTransition::to_exact_easing)
        };
        if duration_ms > 0 && mask != TransitionPropertyMask::NONE {
            resolved.transition = Some(PaintTransition::from_cascade(duration_ms, easing, mask));
        } else {
            resolved.transition = None;
        }
    }
    cascade_transform
}

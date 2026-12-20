//! `ComputedStyle` → `taffy::Style` + `ResolvedStyle` 零解析类型化桥接层。
//!
//! 仅读取 [`ComputedStyle`] 定点/类型化字段，不解析 CSS 字符串。纯新引擎元素叠加全部
//! `out.written`；混合过渡元素按原点序叠加（仅 `utilities`/`inline`/`!important` 可覆写同属性
//! 旧类胜出值），保持既有黄金基线零漂移。

use std::sync::Arc;

use taffy::prelude::{
    Display as TaffyDisplay, FlexDirection, FlexWrap, GridAutoFlow as TaffyGridAutoFlow,
    Position as TaffyPosition, Style,
};
use taffy::style::Direction as TaffyDirection;
use zenui_presentation::SnapshotElement;
use zenui_style::cascade::{
    AspectRatioVal, BlendModeVal, BorderStyleVal, BuiltinAnimationVal, CascadeDirection,
    ComputedLineHeight, ComputedStyle, ContainerTypeVal, DisplayVal, Environment, FlexDirectionVal,
    FlexWrapVal, FontStyleVal, GridAutoFlowVal, GridLinePlacement, Inherited, LegacyCoexistence,
    MatchDepRecorder, ObjectFitVal, OverflowWrapVal, PositionVal, Resolve, ResolveError,
    ResolveInput, ResolveOutput, ScrollbarWidthVal, SpacingVal, StandardProperty, TextAlignVal,
    TextDecorationLineFlags, TextOverflowVal, TextWrapModeVal, ThemeGeneration, Transform2dOp,
    TransitionEasing, TransitionPropertyMask, WebkitBoxOrientVal, WordBreakVal, WrittenProperties,
    ZIndexVal,
};
use zenui_style::{
    Color, ContainerType, Cursor, Direction, LetterSpacing, LoopAnimation, ObjectFit, OverflowWrap,
    PaintTransform, Property, TextAlign, TextDecoration, TextOverflow, TextWrapMode, WordBreak,
};

use crate::SceneError;
use crate::layout::calc_tree::CalcArena;

use super::cascade_bridge_conv::{
    align_content_to_taffy, align_items_to_taffy, align_self_to_taffy, align_x_from_lp,
    align_y_from_lp, append_legacy_transform_ops, box_sizing_to_taffy, clear_to_taffy,
    cursor_to_zenui, float_to_taffy, grid_areas_to_taffy, grid_entry_to_taffy,
    grid_line_names_to_taffy, grid_line_to_taffy, grid_track_size_to_taffy,
    justify_content_to_taffy, justify_items_to_taffy, justify_self_to_taffy,
    legacy_property_superseded_by_cascade, lp_to_taffy, lpa_to_taffy, overflow_to_zenui,
    size_to_lpa, size_to_taffy, try_pack_legacy_transform,
};
use super::cascade_legacy_project::project_legacy_winners_into_computed;

use super::cascade_tree::RetainedCascadeTree;
use super::defaults::{intrinsic_components_sheet, preflight_base_sheet};
use super::motion::CascadeTransform;
use super::paint_visuals::{
    PaintVisuals, overlay_borders_and_radii, overlay_remaining_paint_visuals,
};
use super::style::{LegacyWinners, PaintTransition, ResolvedStyle, Shadow};

/// 一次级联求值并叠加到 `(Style, ResolvedStyle, Cursor)` 的输出。
pub(super) struct CascadeOverlayResult {
    /// 本元素主计算样式（零拷贝共享 `Arc`）。
    pub(super) primary: Arc<ComputedStyle>,
    /// 向后代传播的计算样式（无并存隔离时与 `primary` 共享同一份 `Arc`）。
    pub(super) descendant: Arc<ComputedStyle>,
    /// 本次求值是否存在非继承标准属性通过显式 `inherit` 读取了父节点计算样式。
    pub(super) read_parent_non_inherited: bool,
    /// 本节点写入的全部标准物理属性（含祖先继承），用于多行 `TextInput` 等显式声明判定。
    pub(super) written: WrittenProperties,
    /// 本节点自身显式声明的标准物理属性（不含纯祖先继承，供父子继承动画增量传播剪枝）。
    pub(super) written_explicit: WrittenProperties,
    /// 本节点由高优先级 `revert`/`revert-layer` 回退旧 `utilities` 声明的标准属性掩码。
    pub(super) reverted_utilities_or_above: WrittenProperties,
    /// 保留声明顺序与百分比基数的级联 2D 变换（仅当级联实际写入非空变换时为 `Some`）。
    pub(super) cascade_transform: Option<CascadeTransform>,
    /// 稀疏 S03 扩展绘制属性块（常态全默认时为 `None`）。
    pub(super) paint_visuals: Option<Arc<PaintVisuals>>,
    /// 本元素的 CSS `order`（仅 Flex/Grid 容器用于布局与绘制排序）。
    pub(super) order: i32,
}

/// 若级联树处于激活状态，为该元素运行 [`Resolve::run_with_coexistence_and_deps`] 并叠加到布局/绘制样式上。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_cascade_overlay(
    cascade: &RetainedCascadeTree,
    cascade_env: &Environment,
    element: &SnapshotElement,
    parent_computed: Option<&ComputedStyle>,
    has_intrinsic_border: bool,
    intrinsic_aspect_ratio: Option<f32>,
    legacy_winners: LegacyWinners,
    mut legacy_coexistence: LegacyCoexistence,
    legacy_missing_tokens: Vec<(Property, SceneError)>,
    calcs: &mut CalcArena,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
    dep_recorder: Option<&mut MatchDepRecorder>,
) -> Result<Option<CascadeOverlayResult>, SceneError> {
    if !cascade.is_active() {
        if let Some((_, err)) = legacy_missing_tokens.into_iter().next() {
            return Err(err);
        }
        return Ok(None);
    }
    let Some(facts) = cascade.facts_for(element.key()) else {
        if let Some((_, err)) = legacy_missing_tokens.into_iter().next() {
            return Err(err);
        }
        return Ok(None);
    };
    let inherited = match parent_computed {
        Some(parent) => Inherited::from_parent(parent),
        None => Inherited::root(cascade_env),
    };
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
    .with_ancestor_utilities(cascade.ancestor_utilities(element.key()));
    if let Some(parent) = parent_computed {
        input = input.with_parent_style(parent);
    }
    // S01 并存隔离：仍在旧 `StyleList` 通道、未挂载任何新引擎规则表或原始 CSS `style="..."` 的既有元素，
    // 其类型化 `style:*` 声明仅作用于本元素，由 `Resolve` 单源产出不泄漏的后代传播样式。
    legacy_coexistence.isolate_typed_inline = !element.styles().is_empty()
        && !element.style_set().has_compiled_sheets()
        && !element.style_set().has_raw_inline_decls()
        && !element.inline_decls().iter().any(|d| d.as_decl().is_some());
    let out = Resolve::run_with_coexistence_and_deps(
        input,
        legacy_coexistence,
        element.inline_decls(),
        dep_recorder,
    )
    .map_err(|err| map_resolve_error(element.id(), err))?;

    // 若高优先级级联声明（`utilities` / `inline` / `!important`）或 `revert`/`revert-layer`
    // 覆盖了某旧属性对应的全部物理长手，则落败旧声明的缺失主题令牌错误不再触发；否则原样报错。
    for (prop, err) in legacy_missing_tokens {
        if !legacy_property_superseded_by_cascade(prop, &out) {
            return Err(err);
        }
    }

    let mut cascade_transform = None;
    let mut paint_visuals = None;
    let mut order = 0;
    let parent_dir = parent_computed.map_or(cascade_env.direction, |p| p.props.direction);
    let will_overlay = !out.written.is_empty() || !out.reverted_utilities_or_above.is_empty();
    // 叠加级联前保留未受污染的旧 `ClassList` 求值结果（例如非均匀圆角或复合变换在
    // `overlay_computed_style` 中会清零 `resolved.radius` / `resolved.transform`，
    // 投影回 `ComputedStyle` 时必须读取叠加前各胜出槽位的原始旧值）。
    let legacy_snapshot = (will_overlay && !legacy_winners.is_empty())
        .then(|| (style.clone(), *resolved, *declared_cursor));
    if will_overlay {
        let (tr, pv, ord) = overlay_computed_style(
            &out,
            parent_dir,
            has_intrinsic_border,
            intrinsic_aspect_ratio,
            legacy_winners,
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
    let written_utilities_or_above = out.written_utilities_or_above;
    let reverted_utilities_or_above = out.reverted_utilities_or_above;
    let read_parent_non_inherited = out.read_parent_non_inherited;
    let forced_auto = cascade_env.forced_colors == zenui_style::cascade::ForcedColorsPref::Active
        && out.style.props.forced_color_adjust == zenui_style::cascade::ForcedColorAdjust::Auto;
    let (mut primary, mut descendant) = out.into_primary_and_descendant();
    if !legacy_winners.is_empty() {
        let (leg_style, leg_resolved, leg_cursor) = match legacy_snapshot.as_ref() {
            Some((s, r, c)) => (s, r, *c),
            None => (&*style, &*resolved, *declared_cursor),
        };
        project_legacy_winners_into_computed(
            written_utilities_or_above,
            reverted_utilities_or_above,
            legacy_winners,
            forced_auto,
            leg_style,
            leg_resolved,
            resolved,
            leg_cursor,
            &mut primary,
            &mut descendant,
        );
    }
    Ok(Some(CascadeOverlayResult {
        primary,
        descendant,
        read_parent_non_inherited,
        written,
        written_explicit,
        reverted_utilities_or_above,
        cascade_transform,
        paint_visuals,
        order,
    }))
}

/// 判断属性 `prop` 是否应写入本次叠加（严格对齐 ADR-0074 `base < components < utilities < inline`）：
/// - 旧 `StyleList` 未在冲突集合中胜出时，只要级联写入（含继承）即生效；
/// - 旧 `StyleList` 逻辑上属于 `utilities` 原点：当其胜出时，仅级联 `utilities`、`inline` 或 `!important`
///   （`written_utilities_or_above`）可覆盖旧声明，避免 `css!`（`components`）或纯祖先继承反压旧工具类。
pub(super) fn should_apply(
    out: &ResolveOutput,
    prop: StandardProperty,
    legacy_winners: LegacyWinners,
    legacy_conflicts: &[Property],
) -> bool {
    if out.reverted_utilities_or_above.contains(prop) {
        return true;
    }
    if !out.written.contains(prop) {
        return false;
    }
    if legacy_conflicts.is_empty()
        || legacy_conflicts
            .iter()
            .all(|&p| !legacy_winners.contains(p))
    {
        return true;
    }
    out.written_utilities_or_above.contains(prop)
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
        other => SceneError::Layout {
            message: format!("style cascade failed for node {node:?}: {other}"),
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn overlay_computed_style(
    out: &ResolveOutput,
    parent_dir: CascadeDirection,
    has_intrinsic_border: bool,
    intrinsic_aspect_ratio: Option<f32>,
    legacy_winners: LegacyWinners,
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
        legacy_winners,
        false,
        calcs,
        style,
        resolved,
    );
    let mut vis = PaintVisuals::default();
    overlay_borders_and_paint(
        out,
        has_intrinsic_border,
        legacy_winners,
        false,
        style,
        resolved,
        &mut vis,
    );
    overlay_typography(out, legacy_winners, resolved);
    let cascade_transform =
        overlay_effects_and_misc(out, legacy_winners, resolved, declared_cursor);
    overlay_remaining_paint_visuals(out, legacy_winners, resolved, &mut vis);
    let paint_visuals = (!vis.is_default()).then(|| Arc::new(vis));

    // 显式容器声明同步到 `ResolvedStyle.container`，驱动 `@container` 第二次布局测量。
    if should_apply(
        out,
        StandardProperty::ContainerType,
        legacy_winners,
        &[Property::Container],
    ) {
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
#[allow(clippy::too_many_arguments)]
pub(super) fn overlay_animated_computed_style(
    animated: &ComputedStyle,
    mut diff_written: WrittenProperties,
    parent_dir: CascadeDirection,
    has_intrinsic_border: bool,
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
    let legacy = LegacyWinners::default();
    let order = if diff_written.contains(StandardProperty::Order) {
        overlay_layout(
            &out,
            parent_dir,
            intrinsic_aspect_ratio,
            legacy,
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
            legacy,
            true,
            calcs,
            style,
            resolved,
        );
        base_order
    };
    let mut vis = base_paint_visuals.cloned().unwrap_or_default();
    overlay_borders_and_paint(
        &out,
        has_intrinsic_border,
        legacy,
        true,
        style,
        resolved,
        &mut vis,
    );
    overlay_typography(&out, legacy, resolved);
    let new_tr = overlay_effects_and_misc(&out, legacy, resolved, declared_cursor);
    overlay_remaining_paint_visuals(&out, legacy, resolved, &mut vis);
    let cascade_transform = if touches_transform {
        new_tr
    } else {
        base_cascade_transform.cloned()
    };
    let paint_visuals = (!vis.is_default()).then(|| Arc::new(vis));
    (cascade_transform, paint_visuals, order)
}

/// 判定 `display: -webkit-box` 是否在 ADR-0074 共存裁决中胜出（避免败给旧 `ClassList` `display` 时越权覆写排布或清除 `line-clamp`）。
fn webkit_box_active(out: &ResolveOutput, legacy_winners: LegacyWinners) -> bool {
    out.style.display_webkit_box
        && out.style.layout.display == DisplayVal::FlowRoot
        && should_apply(
            out,
            StandardProperty::Display,
            legacy_winners,
            &[Property::Display],
        )
}

/// 判定 `-webkit-box` / `-webkit-box-orient` 是否允许覆盖旧 `ClassList` 上对应的冲突属性（`FlexDirection` 或 `LineClamp`）。
fn webkit_box_overrides_legacy(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    legacy_conflict: Property,
) -> bool {
    if !legacy_winners.contains(legacy_conflict) {
        return true;
    }
    out.written_utilities_or_above
        .contains(StandardProperty::Display)
        || out
            .reverted_utilities_or_above
            .contains(StandardProperty::Display)
        || out
            .written_utilities_or_above
            .contains(StandardProperty::WebkitBoxOrient)
        || out
            .reverted_utilities_or_above
            .contains(StandardProperty::WebkitBoxOrient)
}

#[allow(clippy::too_many_arguments)]
fn overlay_layout(
    out: &ResolveOutput,
    parent_dir: CascadeDirection,
    intrinsic_aspect_ratio: Option<f32>,
    legacy_winners: LegacyWinners,
    is_animation_overlay: bool,
    calcs: &mut CalcArena,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
) -> i32 {
    let l = &out.style.layout;
    let dir = out.style.props.direction;

    if should_apply(out, StandardProperty::Direction, legacy_winners, &[]) {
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
    if should_apply(out, StandardProperty::BoxSizing, legacy_winners, &[]) {
        style.box_sizing = box_sizing_to_taffy(l.box_sizing);
    }
    if should_apply(out, StandardProperty::Visibility, legacy_winners, &[]) {
        resolved.visibility = l.visibility;
    }
    let display_applies = should_apply(
        out,
        StandardProperty::Display,
        legacy_winners,
        &[Property::Display],
    );
    let webkit_box =
        display_applies && out.style.display_webkit_box && l.display == DisplayVal::FlowRoot;
    let webkit_box_orient_applies =
        webkit_box && webkit_box_overrides_legacy(out, legacy_winners, Property::FlexDirection);
    if display_applies {
        if webkit_box {
            match out.style.webkit_box_orient {
                WebkitBoxOrientVal::Horizontal | WebkitBoxOrientVal::InlineAxis => {
                    style.display = TaffyDisplay::Flex;
                    if webkit_box_orient_applies {
                        style.flex_direction = FlexDirection::Row;
                    }
                }
                WebkitBoxOrientVal::Vertical | WebkitBoxOrientVal::BlockAxis => {
                    style.display = TaffyDisplay::FlowRoot;
                }
            }
        } else {
            style.display = match l.display {
                DisplayVal::None => TaffyDisplay::None,
                DisplayVal::Flex | DisplayVal::InlineFlex => TaffyDisplay::Flex,
                DisplayVal::Grid | DisplayVal::InlineGrid => TaffyDisplay::Grid,
                DisplayVal::FlowRoot => TaffyDisplay::FlowRoot,
                _ => TaffyDisplay::Block,
            };
            if !is_animation_overlay
                && matches!(l.display, DisplayVal::Flex | DisplayVal::InlineFlex)
                && !out.written.contains(StandardProperty::FlexDirection)
                && !legacy_winners.contains(Property::FlexDirection)
            {
                style.flex_direction = FlexDirection::Row;
            }
        }
    }
    if should_apply(
        out,
        StandardProperty::Position,
        legacy_winners,
        &[Property::Position],
    ) {
        style.position = match l.position {
            PositionVal::Fixed => TaffyPosition::Fixed,
            PositionVal::Absolute => TaffyPosition::Absolute,
            PositionVal::Relative | PositionVal::Sticky => TaffyPosition::Relative,
            PositionVal::Static => TaffyPosition::Static,
        };
    }
    if should_apply(out, StandardProperty::Float, legacy_winners, &[]) {
        style.float = float_to_taffy(l.float, parent_dir);
    }
    if should_apply(out, StandardProperty::Clear, legacy_winners, &[]) {
        style.clear = clear_to_taffy(l.clear, parent_dir);
    }
    if should_apply(
        out,
        StandardProperty::Top,
        legacy_winners,
        &[Property::InsetTop],
    ) {
        style.inset.top = lpa_to_taffy(l.insets.top, calcs);
    }
    if should_apply(
        out,
        StandardProperty::Right,
        legacy_winners,
        &[Property::InsetRight],
    ) {
        style.inset.right = lpa_to_taffy(l.insets.right, calcs);
    }
    if should_apply(
        out,
        StandardProperty::Bottom,
        legacy_winners,
        &[Property::InsetBottom],
    ) {
        style.inset.bottom = lpa_to_taffy(l.insets.bottom, calcs);
    }
    if should_apply(
        out,
        StandardProperty::Left,
        legacy_winners,
        &[Property::InsetLeft],
    ) {
        style.inset.left = lpa_to_taffy(l.insets.left, calcs);
    }
    if should_apply(
        out,
        StandardProperty::Width,
        legacy_winners,
        &[Property::Width],
    ) {
        style.size.width = size_to_taffy(l.width, calcs);
    }
    if should_apply(
        out,
        StandardProperty::Height,
        legacy_winners,
        &[Property::Height],
    ) {
        style.size.height = size_to_taffy(l.height, calcs);
    }
    if should_apply(
        out,
        StandardProperty::MinWidth,
        legacy_winners,
        &[Property::MinWidth],
    ) {
        style.min_size.width = size_to_lpa(l.min_width, calcs);
    }
    if should_apply(
        out,
        StandardProperty::MaxWidth,
        legacy_winners,
        &[Property::MaxWidth],
    ) {
        style.max_size.width = size_to_lpa(l.max_width, calcs);
    }
    if should_apply(
        out,
        StandardProperty::MinHeight,
        legacy_winners,
        &[Property::MinHeight],
    ) {
        style.min_size.height = size_to_lpa(l.min_height, calcs);
    }
    if should_apply(
        out,
        StandardProperty::MaxHeight,
        legacy_winners,
        &[Property::MaxHeight],
    ) {
        style.max_size.height = size_to_lpa(l.max_height, calcs);
    }
    if should_apply(
        out,
        StandardProperty::AspectRatio,
        legacy_winners,
        &[Property::AspectRatio],
    ) {
        style.aspect_ratio = match l.aspect_ratio {
            AspectRatioVal::Auto => None,
            AspectRatioVal::Ratio(n, d) => {
                let denom = d.to_f32();
                (denom > 0.0).then_some(n.to_f32() / denom)
            }
            AspectRatioVal::AutoRatio(n, d) => intrinsic_aspect_ratio.or_else(|| {
                let denom = d.to_f32();
                (denom > 0.0).then_some(n.to_f32() / denom)
            }),
        };
    }
    if should_apply(
        out,
        StandardProperty::PaddingTop,
        legacy_winners,
        &[Property::PaddingY, Property::PaddingTop],
    ) {
        style.padding.top = lp_to_taffy(l.padding.top, calcs);
    }
    if should_apply(
        out,
        StandardProperty::PaddingRight,
        legacy_winners,
        &[Property::PaddingX, Property::PaddingRight],
    ) {
        style.padding.right = lp_to_taffy(l.padding.right, calcs);
    }
    if should_apply(
        out,
        StandardProperty::PaddingBottom,
        legacy_winners,
        &[Property::PaddingY, Property::PaddingBottom],
    ) {
        style.padding.bottom = lp_to_taffy(l.padding.bottom, calcs);
    }
    if should_apply(
        out,
        StandardProperty::PaddingLeft,
        legacy_winners,
        &[Property::PaddingX, Property::PaddingLeft],
    ) {
        style.padding.left = lp_to_taffy(l.padding.left, calcs);
    }
    if should_apply(out, StandardProperty::MarginTop, legacy_winners, &[]) {
        style.margin.top = lpa_to_taffy(l.margin.top, calcs);
    }
    if should_apply(out, StandardProperty::MarginRight, legacy_winners, &[]) {
        style.margin.right = lpa_to_taffy(l.margin.right, calcs);
    }
    if should_apply(out, StandardProperty::MarginBottom, legacy_winners, &[]) {
        style.margin.bottom = lpa_to_taffy(l.margin.bottom, calcs);
    }
    if should_apply(out, StandardProperty::MarginLeft, legacy_winners, &[]) {
        style.margin.left = lpa_to_taffy(l.margin.left, calcs);
    }
    if !webkit_box_orient_applies
        && should_apply(
            out,
            StandardProperty::FlexDirection,
            legacy_winners,
            &[Property::FlexDirection],
        )
    {
        style.flex_direction = match l.flex_direction {
            FlexDirectionVal::Row => FlexDirection::Row,
            FlexDirectionVal::RowReverse => FlexDirection::RowReverse,
            FlexDirectionVal::Column => FlexDirection::Column,
            FlexDirectionVal::ColumnReverse => FlexDirection::ColumnReverse,
        };
    }
    if should_apply(
        out,
        StandardProperty::FlexWrap,
        legacy_winners,
        &[Property::FlexWrap],
    ) {
        style.flex_wrap = match l.flex_wrap {
            FlexWrapVal::Nowrap => FlexWrap::NoWrap,
            FlexWrapVal::Wrap => FlexWrap::Wrap,
            FlexWrapVal::WrapReverse => FlexWrap::WrapReverse,
        };
    }
    if should_apply(
        out,
        StandardProperty::FlexGrow,
        legacy_winners,
        &[Property::FlexGrow],
    ) {
        style.flex_grow = l.flex_grow.to_f32().max(0.0);
    }
    if should_apply(
        out,
        StandardProperty::FlexShrink,
        legacy_winners,
        &[Property::FlexShrink, Property::FlexGrow],
    ) {
        style.flex_shrink = l.flex_shrink.to_f32().max(0.0);
    }
    if should_apply(
        out,
        StandardProperty::FlexBasis,
        legacy_winners,
        &[Property::FlexGrow],
    ) {
        style.flex_basis = size_to_taffy(l.flex_basis, calcs);
    }
    if should_apply(
        out,
        StandardProperty::AlignItems,
        legacy_winners,
        &[Property::AlignItems],
    ) {
        style.align_items = align_items_to_taffy(l.align_items);
    }
    if should_apply(
        out,
        StandardProperty::AlignSelf,
        legacy_winners,
        &[Property::AlignSelf],
    ) {
        style.align_self = align_self_to_taffy(l.align_self);
    }
    if should_apply(out, StandardProperty::AlignContent, legacy_winners, &[]) {
        style.align_content = align_content_to_taffy(l.align_content);
    }
    if should_apply(
        out,
        StandardProperty::JustifyContent,
        legacy_winners,
        &[Property::JustifyContent],
    ) {
        let vertical_main_axis = style.display == TaffyDisplay::Flex
            && matches!(
                style.flex_direction,
                FlexDirection::Column | FlexDirection::ColumnReverse
            );
        style.justify_content =
            justify_content_to_taffy(l.justify_content, dir, vertical_main_axis);
    }
    if should_apply(out, StandardProperty::JustifyItems, legacy_winners, &[]) {
        style.justify_items = justify_items_to_taffy(l.justify_items, dir);
    }
    if should_apply(out, StandardProperty::JustifySelf, legacy_winners, &[]) {
        style.justify_self = justify_self_to_taffy(l.justify_self, parent_dir);
    }
    if should_apply(
        out,
        StandardProperty::RowGap,
        legacy_winners,
        &[Property::Gap, Property::RowGap],
    ) {
        style.gap.height = lp_to_taffy(l.row_gap.to_length_percentage(), calcs);
    }
    if should_apply(
        out,
        StandardProperty::ColumnGap,
        legacy_winners,
        &[Property::Gap, Property::ColumnGap],
    ) {
        style.gap.width = lp_to_taffy(l.column_gap.to_length_percentage(), calcs);
    }
    if should_apply(
        out,
        StandardProperty::GridAutoFlow,
        legacy_winners,
        &[Property::GridAutoFlow],
    ) {
        style.grid_auto_flow = match l.grid_auto_flow {
            GridAutoFlowVal::Row => TaffyGridAutoFlow::Row,
            GridAutoFlowVal::Column => TaffyGridAutoFlow::Column,
            GridAutoFlowVal::RowDense => TaffyGridAutoFlow::RowDense,
            GridAutoFlowVal::ColumnDense => TaffyGridAutoFlow::ColumnDense,
        };
    }
    let grid = out.style.grid.as_deref();
    if should_apply(
        out,
        StandardProperty::GridTemplateColumns,
        legacy_winners,
        &[Property::GridTemplateColumns],
    ) {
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
    if should_apply(
        out,
        StandardProperty::GridTemplateRows,
        legacy_winners,
        &[Property::GridTemplateRows],
    ) {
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
    if should_apply(
        out,
        StandardProperty::GridTemplateAreas,
        legacy_winners,
        &[],
    ) {
        style.grid_template_areas = grid
            .and_then(|g| g.template_areas_typed.as_deref())
            .map(grid_areas_to_taffy);
    }
    if should_apply(
        out,
        StandardProperty::GridAutoColumns,
        legacy_winners,
        &[Property::GridAutoColumns],
    ) {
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
    if should_apply(
        out,
        StandardProperty::GridAutoRows,
        legacy_winners,
        &[Property::GridAutoRows],
    ) {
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
    if should_apply(
        out,
        StandardProperty::GridColumnStart,
        legacy_winners,
        &[Property::GridColumn],
    ) {
        style.grid_column.start =
            grid_line_to_taffy(grid.map_or(&default_line, |g| &g.column_start_typed));
    }
    if should_apply(
        out,
        StandardProperty::GridColumnEnd,
        legacy_winners,
        &[Property::GridColumn],
    ) {
        style.grid_column.end =
            grid_line_to_taffy(grid.map_or(&default_line, |g| &g.column_end_typed));
    }
    if should_apply(
        out,
        StandardProperty::GridRowStart,
        legacy_winners,
        &[Property::GridRow],
    ) {
        style.grid_row.start =
            grid_line_to_taffy(grid.map_or(&default_line, |g| &g.row_start_typed));
    }
    if should_apply(
        out,
        StandardProperty::GridRowEnd,
        legacy_winners,
        &[Property::GridRow],
    ) {
        style.grid_row.end = grid_line_to_taffy(grid.map_or(&default_line, |g| &g.row_end_typed));
    }
    if should_apply(out, StandardProperty::Order, legacy_winners, &[]) {
        l.order
    } else {
        0
    }
}

#[allow(clippy::too_many_arguments)]
fn overlay_borders_and_paint(
    out: &ResolveOutput,
    has_intrinsic_border: bool,
    legacy_winners: LegacyWinners,
    is_animation_overlay: bool,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    vis: &mut PaintVisuals,
) {
    let l = &out.style.layout;
    let p = &out.style.paint;

    if should_apply(
        out,
        StandardProperty::BackgroundColor,
        legacy_winners,
        &[Property::Background],
    ) {
        resolved.background = Some(Color::Literal(p.background_color.0));
    }
    let color_applies = should_apply(
        out,
        StandardProperty::Color,
        legacy_winners,
        &[Property::TextColor],
    );
    if color_applies {
        resolved.text_color = Some(Color::Literal(out.style.text.color.0));
    }

    overlay_borders_and_radii(
        out,
        has_intrinsic_border,
        legacy_winners,
        is_animation_overlay,
        color_applies,
        style,
        resolved,
        vis,
    );

    // CSS `outline-style: none|hidden` 抑制轮廓绘制，即使 `outline-width` 非零；
    // 仅声明可见 `outline-style: solid` 而未写 `outline-width` 时不得用 CSS 初始 `3px` 覆写旧 `outline-*` 宽度。
    let outline_s = should_apply(
        out,
        StandardProperty::OutlineStyle,
        legacy_winners,
        &[Property::OutlineWidth],
    );
    let outline_w = should_apply(
        out,
        StandardProperty::OutlineWidth,
        legacy_winners,
        &[Property::OutlineWidth],
    );
    if outline_s || outline_w {
        let suppressed = matches!(
            p.outline_style,
            BorderStyleVal::None | BorderStyleVal::Hidden
        );
        if suppressed && outline_s {
            resolved.outline_width = 0.0;
        } else if outline_w {
            let active =
                !suppressed || (legacy_winners.contains(Property::OutlineWidth) && !outline_s);
            resolved.outline_width = if active {
                p.outline_width.to_f32_px().max(0.0)
            } else {
                0.0
            };
        } else if !legacy_winners.contains(Property::OutlineWidth)
            && (!is_animation_overlay || resolved.outline_width == 0.0)
        {
            resolved.outline_width = p.outline_width.to_f32_px().max(0.0);
        }
    }
    let outline_c = should_apply(
        out,
        StandardProperty::OutlineColor,
        legacy_winners,
        &[Property::OutlineColor],
    );
    if outline_c {
        if !(is_animation_overlay
            && resolved.outline_color.is_none()
            && out
                .style
                .is_direct_current_color(StandardProperty::OutlineColor))
        {
            resolved.outline_color = Some(Color::Literal(p.outline_color.0));
        }
    } else if !is_animation_overlay
        && !legacy_winners.contains(Property::OutlineColor)
        && resolved.outline_width > 0.0
        && (outline_s || outline_w || color_applies)
    {
        // CSS 初始 `outline-color` 为 `currentColor`：级联驱动可见轮廓或前景色时防止绘制层回落 `palette.ring`。
        resolved.outline_color = Some(Color::Literal(p.outline_color.0));
    }
    if should_apply(
        out,
        StandardProperty::OutlineOffset,
        legacy_winners,
        &[Property::OutlineOffset],
    ) {
        resolved.outline_offset = p.outline_offset.to_f32_px();
    }
    if should_apply(
        out,
        StandardProperty::Opacity,
        legacy_winners,
        &[Property::Opacity],
    ) {
        resolved.opacity = p.opacity.to_f32().clamp(0.0, 1.0);
    }
    if should_apply(
        out,
        StandardProperty::ZIndex,
        legacy_winners,
        &[Property::ZIndex],
    ) {
        resolved.z_index = match l.z_index {
            ZIndexVal::Auto => None,
            ZIndexVal::Integer(n) => Some(n),
        };
    }
    if should_apply(out, StandardProperty::Isolation, legacy_winners, &[]) {
        resolved.isolation = l.isolation;
    }
    if should_apply(out, StandardProperty::PointerEvents, legacy_winners, &[]) {
        resolved.pointer_events = out.style.props.pointer_events;
    }
    if should_apply(out, StandardProperty::UserSelect, legacy_winners, &[]) {
        resolved.user_select = out.style.props.user_select;
    }
    if should_apply(
        out,
        StandardProperty::OverflowX,
        legacy_winners,
        &[Property::OverflowX],
    ) {
        resolved.overflow_x = overflow_to_zenui(l.overflow_x);
    }
    if should_apply(
        out,
        StandardProperty::OverflowY,
        legacy_winners,
        &[Property::OverflowY],
    ) {
        resolved.overflow_y = overflow_to_zenui(l.overflow_y);
    }
    if should_apply(
        out,
        StandardProperty::ScrollbarWidth,
        legacy_winners,
        &[Property::ScrollbarWidth],
    ) {
        resolved.scrollbar_width = match out.style.props.scrollbar_width {
            ScrollbarWidthVal::Auto => None,
            ScrollbarWidthVal::Thin => Some(6.0),
            ScrollbarWidthVal::None => Some(0.0),
        };
    }
    if should_apply(
        out,
        StandardProperty::BoxShadow,
        legacy_winners,
        &[Property::Shadow],
    ) {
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
    if should_apply(
        out,
        StandardProperty::StrokeWidth,
        legacy_winners,
        &[Property::IconStroke],
    ) {
        resolved.icon_stroke = p.stroke_width.resolve_px(24.0).max(0.0);
    }
    if should_apply(
        out,
        StandardProperty::ObjectFit,
        legacy_winners,
        &[Property::ObjectFit],
    ) {
        resolved.object_fit = match p.object_fit {
            ObjectFitVal::Contain => ObjectFit::Contain,
            ObjectFitVal::Cover => ObjectFit::Cover,
            ObjectFitVal::Fill => ObjectFit::Fill,
            ObjectFitVal::None => ObjectFit::None,
            ObjectFitVal::ScaleDown => ObjectFit::ScaleDown,
        };
    }
    if should_apply(
        out,
        StandardProperty::ObjectPosition,
        legacy_winners,
        &[Property::ObjectPositionX, Property::ObjectPositionY],
    ) {
        let pos = p.object_position_val;
        resolved.image_align_x = align_x_from_lp(pos.x);
        resolved.image_align_y = align_y_from_lp(pos.y);
    }
}

pub(super) fn overlay_typography(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    resolved: &mut ResolvedStyle,
) {
    let t = &out.style.text;
    if should_apply(out, StandardProperty::FontFamily, legacy_winners, &[]) {
        resolved.text.font_family = t.font_family;
    }
    // `Resolve` 已将 `env.text_scale` 应用于 `font_size`，此处直接使用，绝不二次缩放。
    if should_apply(
        out,
        StandardProperty::FontSize,
        legacy_winners,
        &[Property::FontSize],
    ) {
        resolved.text.size = t.font_size.to_f32_px().max(0.0);
    }
    if should_apply(
        out,
        StandardProperty::FontWeight,
        legacy_winners,
        &[Property::FontWeight],
    ) {
        resolved.text.weight = t.font_weight;
    }
    if should_apply(out, StandardProperty::FontStyle, legacy_winners, &[]) {
        resolved.text.font_style = t.font_style;
        resolved.text.font_oblique_angle_cdeg = if t.font_style == FontStyleVal::Oblique {
            out.style.font_oblique_angle_cdeg()
        } else {
            0
        };
    }
    if should_apply(out, StandardProperty::FontStretch, legacy_winners, &[]) {
        resolved.text.font_stretch = t.font_stretch;
    }
    if should_apply(
        out,
        StandardProperty::FontVariantNumeric,
        legacy_winners,
        &[],
    ) {
        resolved.text.font_variant_numeric = t.font_variant_numeric;
    }
    if should_apply(
        out,
        StandardProperty::WebkitLineClamp,
        legacy_winners,
        &[Property::LineClamp],
    ) {
        resolved.text.line_clamp = (t.line_clamp > 0).then_some(t.line_clamp);
    }
    if webkit_box_active(out, legacy_winners)
        && webkit_box_overrides_legacy(out, legacy_winners, Property::LineClamp)
        && matches!(
            out.style.webkit_box_orient,
            WebkitBoxOrientVal::Horizontal | WebkitBoxOrientVal::InlineAxis
        )
    {
        resolved.text.line_clamp = None;
    }
    if should_apply(
        out,
        StandardProperty::LineHeight,
        legacy_winners,
        &[Property::LineHeight],
    ) {
        resolved.text.line_height = match t.line_height {
            ComputedLineHeight::Normal => 1.5,
            ComputedLineHeight::Number(n) => n.to_f32().max(0.0),
            ComputedLineHeight::Px(px) => {
                if resolved.text.size > 0.0 {
                    (px.to_f32_px() / resolved.text.size).max(0.0)
                } else {
                    0.0
                }
            }
        };
    }
    if should_apply(
        out,
        StandardProperty::LetterSpacing,
        legacy_winners,
        &[Property::LetterSpacing],
    ) {
        resolved.text.letter_spacing = match t.letter_spacing {
            SpacingVal::Normal => LetterSpacing::from_fixed(0),
            SpacingVal::Px(px) => {
                let em = px.to_f32_px() / resolved.text.size.max(1.0);
                let fixed = (em * 64.0)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                LetterSpacing::from_fixed(fixed)
            }
            SpacingVal::Percent(pct) => {
                let fixed = (pct.to_f32_ratio() * 64.0)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                LetterSpacing::from_fixed(fixed)
            }
            SpacingVal::Calc(lp) => {
                let px = lp.resolve_px(resolved.text.size.max(1.0));
                let em = px / resolved.text.size.max(1.0);
                let fixed = (em * 64.0)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                LetterSpacing::from_fixed(fixed)
            }
        };
    }
    if should_apply(
        out,
        StandardProperty::TextAlign,
        legacy_winners,
        &[Property::TextAlign],
    ) {
        resolved.text.align = match t.text_align {
            TextAlignVal::Start | TextAlignVal::Justify => TextAlign::Start,
            TextAlignVal::End => TextAlign::End,
            TextAlignVal::Left => TextAlign::Left,
            TextAlignVal::Right => TextAlign::Right,
            TextAlignVal::Center => TextAlign::Center,
        };
    }
    if should_apply(
        out,
        StandardProperty::TextDecorationLine,
        legacy_winners,
        &[Property::TextDecoration],
    ) {
        resolved.text.decoration = if t
            .text_decoration_line
            .contains(TextDecorationLineFlags::UNDERLINE)
        {
            TextDecoration::Underline
        } else if t
            .text_decoration_line
            .contains(TextDecorationLineFlags::LINE_THROUGH)
        {
            TextDecoration::LineThrough
        } else {
            TextDecoration::None
        };
    }
    if should_apply(
        out,
        StandardProperty::TextOverflow,
        legacy_winners,
        &[Property::TextOverflow],
    ) {
        resolved.text.text_overflow = match t.text_overflow {
            TextOverflowVal::Clip => TextOverflow::Clip,
            TextOverflowVal::Ellipsis => TextOverflow::Ellipsis,
        };
    }
    if should_apply(
        out,
        StandardProperty::TextWrapMode,
        legacy_winners,
        &[Property::TextWrap],
    ) {
        resolved.text.text_wrap = match t.text_wrap_mode {
            TextWrapModeVal::Wrap => TextWrapMode::Wrap,
            TextWrapModeVal::Nowrap => TextWrapMode::NoWrap,
        };
    }
    if should_apply(
        out,
        StandardProperty::WordBreak,
        legacy_winners,
        &[Property::WordBreak],
    ) {
        resolved.text.word_break = match t.word_break {
            WordBreakVal::Normal | WordBreakVal::AutoPhrase => WordBreak::Normal,
            WordBreakVal::BreakAll => WordBreak::BreakAll,
            WordBreakVal::KeepAll => WordBreak::KeepAll,
        };
    }
    if should_apply(
        out,
        StandardProperty::OverflowWrap,
        legacy_winners,
        &[Property::OverflowWrap],
    ) {
        resolved.text.overflow_wrap = match t.overflow_wrap {
            OverflowWrapVal::Normal => OverflowWrap::Normal,
            OverflowWrapVal::BreakWord => OverflowWrap::BreakWord,
            OverflowWrapVal::Anywhere => OverflowWrap::Anywhere,
        };
    }
}

fn overlay_effects_and_misc(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
) -> Option<CascadeTransform> {
    if should_apply(
        out,
        StandardProperty::Cursor,
        legacy_winners,
        &[Property::Cursor],
    ) {
        *declared_cursor = cursor_to_zenui(out.style.props.cursor);
    }
    let effects = out.style.effects.as_deref();
    if should_apply(out, StandardProperty::MixBlendMode, legacy_winners, &[]) {
        resolved.mix_blend_mode = effects.map_or(BlendModeVal::Normal, |e| e.mix_blend_mode);
    }
    if should_apply(out, StandardProperty::Filter, legacy_winners, &[]) {
        resolved.has_declared_filter = effects
            .and_then(|e| e.filter_ops.as_deref())
            .is_some_and(|ops| !ops.is_empty());
    }
    let mut cascade_transform = None;
    let apply_tr = should_apply(
        out,
        StandardProperty::Transform,
        legacy_winners,
        &[Property::Transform],
    );
    let apply_tl = should_apply(out, StandardProperty::Translate, legacy_winners, &[]);
    let apply_rt = should_apply(out, StandardProperty::Rotate, legacy_winners, &[]);
    let apply_sc = should_apply(out, StandardProperty::Scale, legacy_winners, &[]);
    if apply_tr || apply_tl || apply_rt || apply_sc {
        // CSS Transforms 2 组合顺序：`translate` → `rotate` → `scale` → `transform` 声明列。
        // 若级联仅声明独立长手（`translate`/`rotate`/`scale`）而未覆盖 `transform`，保留旧类 `resolved.transform` 作为末尾阶段。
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
        if !apply_tr && (resolved.has_declared_transform || !resolved.transform.is_identity()) {
            append_legacy_transform_ops(
                resolved.transform,
                resolved.has_declared_transform,
                &mut ops,
            );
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
    let apply_dur = should_apply(
        out,
        StandardProperty::TransitionDuration,
        legacy_winners,
        &[Property::Transition],
    );
    let apply_tf = should_apply(
        out,
        StandardProperty::TransitionTimingFunction,
        legacy_winners,
        &[Property::Transition],
    );
    let apply_prop = should_apply(
        out,
        StandardProperty::TransitionProperty,
        legacy_winners,
        &[Property::Transition],
    );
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
    let apply_anim_name = should_apply(
        out,
        StandardProperty::AnimationName,
        legacy_winners,
        &[Property::Animation],
    );
    let apply_anim_dur = should_apply(
        out,
        StandardProperty::AnimationDuration,
        legacy_winners,
        &[Property::Animation],
    );
    let apply_anim_tf = should_apply(
        out,
        StandardProperty::AnimationTimingFunction,
        legacy_winners,
        &[Property::Animation],
    );
    if apply_anim_name {
        resolved.animation =
            match effects.map_or(BuiltinAnimationVal::None, |e| e.builtin_animation) {
                BuiltinAnimationVal::None => LoopAnimation::None,
                BuiltinAnimationVal::Spin => LoopAnimation::Spin,
                BuiltinAnimationVal::Pulse => LoopAnimation::Pulse,
            };
        if !resolved.animation.is_running() {
            resolved.loop_period_ms = None;
            resolved.loop_easing = None;
        }
    }
    if resolved.animation.is_running() {
        if apply_anim_dur {
            resolved.loop_period_ms =
                Some(effects.map_or(0, |e| e.animation_duration.millis().max(0) as u32));
            // 仅覆盖周期而未覆写缓动函数时保留旧内建动画的默认缓动曲线（spin=linear, pulse=ease-in-out）。
            if !apply_anim_tf && resolved.loop_easing.is_none() {
                resolved.loop_easing = Some(match resolved.animation {
                    LoopAnimation::Spin => TransitionEasing::LINEAR,
                    LoopAnimation::Pulse => TransitionEasing::EASE_IN_OUT,
                    LoopAnimation::None => TransitionEasing::EASE,
                });
            }
        }
        if apply_anim_tf {
            resolved.loop_easing = Some(
                effects
                    .and_then(|e| e.animation_easing)
                    .unwrap_or(TransitionEasing::EASE),
            );
        }
    }
    cascade_transform
}

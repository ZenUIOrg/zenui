//! 伪元素盒（`::before` / `::after`）与伪元素文本覆写（`::placeholder` / `::selection`）。
//!
//! 职责边界：
//! - `::before` 与 `::after` 作为源元素 Taffy 树内的合成子节点参与布局、绘制与
//!   [`PaintCache`](crate::PaintCache) 增量 damage，但**绝不进入** [`Scene::elements`]、
//!   指针命中测试或 UIA 辅助功能树；
//! - `::placeholder` 与 `::selection` 作为稀疏字段挂在 [`PaintVisuals`] 上，驱动
//!   `<text-input>` 占位符与文本选区高亮的整形和绘制；
//! - 所有级联求值与属性叠加复用 `cascade_bridge::overlay_computed_style` 单源转换，
//!   无影子样式表或分叉转换路径。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use taffy::prelude::Style;
use zenui_presentation::{NodeId, SnapshotElement};
use zenui_style::cascade::{
    CascadeDirection, CascadePseudoElement, ComputedStyle, ContentVal, DisplayVal, Environment,
    Inherited, LengthPercentageOrAuto, MatchDepRecorder, PseudoElementMask, Resolve, ResolveInput,
    ResolveOutput, StandardProperty, TextAlignVal, TextDecorationLineFlags, TextDecorationStyleVal,
    TextDecorationThicknessVal, TextOverflowVal, TextShadowLayer, ThemeGeneration,
    ViewportUseFlags, WrittenProperties,
};
use zenui_style::{Color, Direction, TextDecoration};

use crate::SceneError;
use crate::layout::calc_tree::{CalcArena, CalcTaffyTree};
use crate::layout::geometry::{Point, Rect};
use crate::layout::{container_style, layout_error, text_leaf_style};
use crate::text::{TextContext, TextShaper, TextStyle};

use super::build::Kind;
use super::cascade_bridge::{
    map_resolve_error, overlay_computed_style, overlay_typography,
    verify_computed_style_capabilities, verify_render_capabilities,
};
use super::cascade_bridge_conv::apply_effective_contain_and_overflow;
use super::cascade_tree::RetainedCascadeTree;
use super::clip_path::{compute_world_paint_bounds, resolve_element_clip_path};
use super::defaults::{intrinsic_components_sheet, preflight_base_sheet};
use super::interaction::SceneEnv;
use super::motion::{CascadeTransform, Motion, PaintMatrix, SampledTransform};
use super::paint_visuals::{
    DynamicColorOverride, PaintVisuals, compute_transform_origin, dynamic_color_from_computed,
    transform_reference_box,
};
use super::property_tree::{ClipId, ClipShape, EffectGroupKey, EffectId, TransformId};
use super::retained::{NodeMeta, RetainedLayout, invalidate};
use super::stacking::{CollectedNode, CollectedTree, SceneLayer, element_has_filter_op};
use super::style::{Intrinsic, ResolvedStyle, SizeContext};
use super::style_interp::{
    expand_for_text_overflow_effects, paint_bounds, physical_text_align, taffy_direction,
    text_decorations, translated_runs,
};
use super::{DecorationKind, PaintElement, Scene, TextRun, Visual};

/// 生成盒伪元素槽位（`::before` / `::after`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PseudoSlot {
    /// 源元素首个子节点之前生成的 `::before` 盒。
    Before,
    /// 源元素末个子节点之后生成的 `::after` 盒。
    After,
}

impl PseudoSlot {
    /// 映射到级联引擎的 [`CascadePseudoElement`]。
    pub(super) const fn to_cascade(self) -> CascadePseudoElement {
        match self {
            Self::Before => CascadePseudoElement::Before,
            Self::After => CascadePseudoElement::After,
        }
    }
}

/// 绘制记录的稳定增量身份：区分源元素与其 `::before`/`::after` 合成盒。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PaintKey {
    /// 快照中的真实元素节点。
    Node(NodeId),
    /// 归属于指定源元素的 `::before` 或 `::after` 合成伪元素盒。
    Pseudo(NodeId, PseudoSlot),
}

/// 场景中的只读伪元素盒快照（`::before` / `::after`）。
///
/// 伪元素盒参与布局、绘制与增量 damage，但绝不进入 [`Scene::elements`]、
/// 指针命中测试或 UIA 辅助功能树。
#[derive(Clone, Debug)]
pub struct PseudoSceneElement {
    owner: NodeId,
    slot: PseudoSlot,
    rect: Rect,
    clip: Rect,
    content_rect: Rect,
    paint_bounds: Rect,
    computed: Arc<ComputedStyle>,
    resolved: ResolvedStyle,
    layer: SceneLayer,
    text: Vec<TextRun>,
    text_content: String,
}

impl PseudoSceneElement {
    /// 所属源元素的稳定 [`NodeId`]。
    pub const fn owner(&self) -> NodeId {
        self.owner
    }

    /// 伪元素槽位（[`PseudoSlot::Before`] 或 [`PseudoSlot::After`]）。
    pub const fn slot(&self) -> PseudoSlot {
        self.slot
    }

    /// 伪元素边框盒的绝对场景逻辑矩形。
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// 伪元素生效的裁剪矩形（场景坐标）。
    pub const fn clip(&self) -> Rect {
        self.clip
    }

    /// 未平移的内容坐标边框盒。
    pub const fn content_rect(&self) -> Rect {
        self.content_rect
    }

    /// 变换、阴影与外轮廓扩展后的保守绘制边界（场景坐标）。
    pub const fn paint_bounds(&self) -> Rect {
        self.paint_bounds
    }

    /// 伪元素实时级联计算样式（含动效采样）。
    pub fn computed_style(&self) -> &ComputedStyle {
        &self.computed
    }

    /// 伪元素解析后的绘制样式。
    pub const fn resolved_style(&self) -> ResolvedStyle {
        self.resolved
    }

    /// 伪元素所处的窗口层。
    pub const fn layer(&self) -> SceneLayer {
        self.layer
    }

    /// 伪元素生成的已整形字形 run（场景坐标）。
    pub fn text(&self) -> &[TextRun] {
        &self.text
    }

    /// 伪元素 `content` 求值后的文本内容。
    pub fn text_content(&self) -> &str {
        &self.text_content
    }
}

/// `::placeholder` 伪元素在 `<text-input>` 显示占位符时的完整文本绘制覆写。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlaceholderVisual {
    /// 显式 `::placeholder { color }`（`None` 时沿用控件文本色）。
    pub(crate) color: Option<Color>,
    /// 显式 `::placeholder { background-color }`（仅在显示占位符时绘制于内容盒）。
    pub(crate) background_color: Option<DynamicColorOverride>,
    /// `::placeholder { opacity }`（默认 `1.0`，绘制时在外层元素不透明度隔离组内单独成组）。
    pub(crate) opacity: f32,
    /// `::placeholder` 显式排版覆写合成后的 [`TextStyle`]（`None` 时零开销直接沿用源控件实时样式）。
    pub(crate) text_style: Option<TextStyle>,
    /// `::placeholder` 是否显式声明了 `text-shadow`。
    pub(crate) text_shadows_explicit: bool,
    /// `::placeholder` 显式声明的 `text-shadow` 列表。
    pub(crate) text_shadows: Option<Arc<[TextShadowLayer]>>,
    /// `::placeholder` 显式声明的装饰线掩码（`None` 时沿用源控件）。
    pub(crate) text_decoration_line: Option<TextDecorationLineFlags>,
    /// `::placeholder` 显式声明的装饰线颜色（区分未覆写、动态 `currentColor` 与字面色）。
    pub(crate) text_decoration_color: DynamicColorOverride,
    /// `::placeholder` 显式声明的装饰线样式（`None` 时沿用源控件）。
    pub(crate) text_decoration_style: Option<TextDecorationStyleVal>,
    /// `::placeholder` 显式声明的装饰线粗细（`None` 时沿用源控件）。
    pub(crate) text_decoration_thickness: Option<TextDecorationThicknessVal>,
    /// `::placeholder` 显式声明的下划线偏移（`None` 时沿用源控件）。
    pub(crate) text_underline_offset: Option<LengthPercentageOrAuto>,
}

/// `::selection` 伪元素在文本选区上的绘制覆写（涵盖 `background-color`、`color`、
/// `text-shadow` 与 `text-decoration-*`）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SelectionVisual {
    pub(crate) background_color: Option<DynamicColorOverride>,
    pub(crate) color: Option<Color>,
    pub(crate) text_shadows_explicit: bool,
    pub(crate) text_shadows: Option<Arc<[TextShadowLayer]>>,
    pub(crate) text_decoration_line: Option<TextDecorationLineFlags>,
    pub(crate) text_decoration_color: DynamicColorOverride,
    pub(crate) text_decoration_style: Option<TextDecorationStyleVal>,
    pub(crate) text_decoration_thickness: Option<TextDecorationThicknessVal>,
    pub(crate) text_underline_offset: Option<LengthPercentageOrAuto>,
}

impl SelectionVisual {
    pub(crate) fn has_non_line_decoration_override(&self) -> bool {
        self.text_decoration_color != DynamicColorOverride::Inherit
            || self.text_decoration_style.is_some()
            || self.text_decoration_thickness.is_some()
            || self.text_underline_offset.is_some()
    }
}

/// 已解析的单个 `::before` 或 `::after` 合成盒布局与绘制输入。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ResolvedPseudoBox {
    pub(super) computed: Arc<ComputedStyle>,
    pub(super) written_explicit: WrittenProperties,
    pub(super) owner_logical_align: TextAlignVal,
    pub(super) style: Style,
    pub(super) pre_gutter_box: Option<super::scroll_snap::PreGutterBox>,
    pub(super) order: i32,
    pub(super) resolved: ResolvedStyle,
    pub(super) cascade_transform: Option<CascadeTransform>,
    pub(super) paint_visuals: Option<Arc<PaintVisuals>>,
    pub(super) text: String,
}

/// 保留在 Taffy 树中的单个伪元素合成节点记录。
#[derive(Clone, Debug)]
pub(super) struct PseudoNodeEntry {
    pub(super) box_node: TaffyNodeId,
    pub(super) text_node: Option<TaffyNodeId>,
    pub(super) text_content: String,
}

/// 元素级伪元素解析结果（生成盒 + `::placeholder` / `::selection` 覆写 + 动态视口读取位）。
pub(super) struct ResolvedPseudos {
    pub(super) before: Option<ResolvedPseudoBox>,
    pub(super) after: Option<ResolvedPseudoBox>,
    pub(super) placeholder: Option<PlaceholderVisual>,
    pub(super) selection: Option<SelectionVisual>,
    pub(super) viewport_used: ViewportUseFlags,
}

/// 计算 `<text-input>` 当前显示文本应使用的 [`TextStyle`]（占位符激活时直接复用已合成的 `::placeholder` 排版覆写）。
pub(super) fn effective_input_text_style(
    is_placeholder: bool,
    resolved: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
) -> TextStyle {
    if is_placeholder
        && let Some(ts) = visuals
            .and_then(|v| v.placeholder_visual.as_ref())
            .and_then(|ph| ph.text_style)
    {
        return ts;
    }
    resolved.text_style()
}

/// 源元素在动效帧偏离目标态时，按当前帧 `anim_computed` 实时重算内联伪元素（`::placeholder` / `::selection`）。
///
/// 无匹配伪元素掩码或本帧未触及任何可被内联伪元素继承/引用的属性时 O(1) 零分配短路。
#[cfg_attr(not(feature = "motion"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(super) fn refresh_animated_inline_pseudos(
    cascade: &RetainedCascadeTree,
    cascade_env: &Environment,
    element: &SnapshotElement,
    intrinsic: Intrinsic,
    anim_computed: &ComputedStyle,
    diff_written: WrittenProperties,
    slots_changed: bool,
    owner_resolved: ResolvedStyle,
    owner_logical_align: TextAlignVal,
    paint_visuals: &mut Option<Arc<PaintVisuals>>,
) -> Result<(), SceneError> {
    let mask = cascade.pseudo_mask(element.key());
    let has_ph = intrinsic == Intrinsic::TextInput && mask.contains(PseudoElementMask::PLACEHOLDER);
    let has_sel = mask.contains(PseudoElementMask::SELECTION);
    if (!has_ph && !has_sel) || (!slots_changed && !touches_inline_pseudo_deps(diff_written)) {
        return Ok(());
    }
    let Some(base_facts) = cascade.facts_for(element.key()) else {
        return Ok(());
    };
    let inherited = Inherited::from_animated_parent(anim_computed, diff_written);
    let ctx = PseudoResolveCtx {
        element,
        base_facts: &base_facts,
        inherited: &inherited,
        primary_computed: anim_computed,
        ancestor_comps: cascade.ancestor_components(element.key()),
        ancestor_utils: cascade.ancestor_utilities(element.key()),
        cascade_env,
    };

    let mut ignored_vp = ViewportUseFlags::NONE;
    if has_ph {
        let fresh_ph = resolve_placeholder_visual(
            &ctx,
            owner_resolved,
            owner_logical_align,
            None,
            &mut ignored_vp,
        )?;
        if paint_visuals
            .as_deref()
            .and_then(|v| v.placeholder_visual.as_ref())
            != fresh_ph.as_ref()
        {
            let pv = paint_visuals.get_or_insert_with(|| Arc::new(PaintVisuals::default()));
            Arc::make_mut(pv).placeholder_visual = fresh_ph;
        }
    }
    if has_sel {
        let fresh_sel = resolve_selection_visual(&ctx, None, &mut ignored_vp)?;
        if paint_visuals
            .as_deref()
            .and_then(|v| v.selection_visual.as_ref())
            != fresh_sel.as_ref()
        {
            let pv = paint_visuals.get_or_insert_with(|| Arc::new(PaintVisuals::default()));
            Arc::make_mut(pv).selection_visual = fresh_sel;
        }
    }
    if paint_visuals
        .as_deref()
        .is_some_and(PaintVisuals::is_default)
    {
        *paint_visuals = None;
    }
    Ok(())
}

struct PseudoResolveCtx<'a> {
    element: &'a SnapshotElement,
    base_facts: &'a zenui_style::cascade::Facts,
    inherited: &'a Inherited,
    primary_computed: &'a ComputedStyle,
    ancestor_comps: &'a [zenui_style::cascade::SheetRef],
    ancestor_utils: &'a [zenui_style::cascade::SheetRef],
    cascade_env: &'a Environment,
}

impl PseudoResolveCtx<'_> {
    fn run(
        &self,
        pseudo: CascadePseudoElement,
        dep_recorder: Option<&mut MatchDepRecorder>,
    ) -> Result<ResolveOutput, SceneError> {
        let facts = self.base_facts.clone().with_pseudo_element(Some(pseudo));
        let input = ResolveInput::new(
            self.element.style_set(),
            &facts,
            self.inherited,
            self.cascade_env,
            ThemeGeneration::new(0),
        )
        .with_default_sheets(
            Some(preflight_base_sheet()),
            Some(intrinsic_components_sheet()),
        )
        .with_ancestor_components(self.ancestor_comps)
        .with_ancestor_utilities(self.ancestor_utils)
        .with_parent_style(self.primary_computed);
        verify_render_capabilities(
            self.element.id(),
            self.element.style_set(),
            self.ancestor_comps,
            self.ancestor_utils,
            &[],
            self.cascade_env.theme_vars.required_caps(),
        )?;
        // CSS 内联 `style="..."` 永不作用于伪元素，因此传入空内联声明切片。
        let out = Resolve::run_with_extra_inline_and_deps(input, &[], dep_recorder)
            .map_err(|err| map_resolve_error(self.element.id(), err))?;
        verify_computed_style_capabilities(self.element.id(), &out.style)?;
        Ok(out)
    }
}

const INLINE_PSEUDO_TYPO_PROPS: &[StandardProperty] = {
    use StandardProperty as P;
    &[
        P::FontFamily,
        P::FontSize,
        P::FontWeight,
        P::FontStyle,
        P::FontStretch,
        P::FontVariantCaps,
        P::FontVariantNumeric,
        P::FontFeatureSettings,
        P::FontVariationSettings,
        P::WebkitFontSmoothing,
        P::WebkitLineClamp,
        P::LineHeight,
        P::LetterSpacing,
        P::WordSpacing,
        P::TextAlign,
        P::TextIndent,
        P::TextTransform,
        P::TextDecorationLine,
        P::TextOverflow,
        P::TextWrapMode,
        P::TextWrapStyle,
        P::WhiteSpaceCollapse,
        P::WordBreak,
        P::OverflowWrap,
        P::Hyphens,
        P::TabSize,
        P::Direction,
    ]
};

#[cfg_attr(not(feature = "motion"), allow(dead_code))]
fn touches_inline_pseudo_deps(diff_written: WrittenProperties) -> bool {
    use StandardProperty as P;
    const EXTRA: &[StandardProperty] = &[
        P::TextDecorationColor,
        P::TextDecorationStyle,
        P::TextDecorationThickness,
        P::TextUnderlineOffset,
        P::Color,
        P::BackgroundColor,
        P::Opacity,
        P::TextShadow,
    ];
    INLINE_PSEUDO_TYPO_PROPS
        .iter()
        .chain(EXTRA.iter())
        .any(|&p| diff_written.contains(p))
}

/// 按元素有效 [`PseudoElementMask`] 解析 `::before`/`::after`/`::placeholder`/`::selection`。
///
/// 无任何伪元素规则命中掩码时 O(1) 短路返回，零额外 `Resolve` 调用与堆分配。
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_pseudo_elements(
    cascade: &RetainedCascadeTree,
    cascade_env: &Environment,
    element: &SnapshotElement,
    intrinsic: Intrinsic,
    primary_computed: &ComputedStyle,
    owner_resolved: ResolvedStyle,
    owner_logical_align: TextAlignVal,
    calcs: &mut CalcArena,
    mut dep_recorder: Option<&mut MatchDepRecorder>,
) -> Result<Option<ResolvedPseudos>, SceneError> {
    let mask = cascade.pseudo_mask(element.key());
    if mask.is_empty() {
        return Ok(None);
    }
    let Some(base_facts) = cascade.facts_for(element.key()) else {
        return Ok(None);
    };
    let inherited = Inherited::from_parent(primary_computed);
    let ctx = PseudoResolveCtx {
        element,
        base_facts: &base_facts,
        inherited: &inherited,
        primary_computed,
        ancestor_comps: cascade.ancestor_components(element.key()),
        ancestor_utils: cascade.ancestor_utilities(element.key()),
        cascade_env,
    };

    let mut viewport_used = ViewportUseFlags::NONE;
    let allow_boxes = !intrinsic.is_leaf();
    let before = if allow_boxes && mask.contains(PseudoElementMask::BEFORE) {
        resolve_generated_box(
            &ctx,
            PseudoSlot::Before,
            owner_resolved,
            owner_logical_align,
            calcs,
            dep_recorder.as_deref_mut(),
            &mut viewport_used,
        )?
    } else {
        None
    };
    let after = if allow_boxes && mask.contains(PseudoElementMask::AFTER) {
        resolve_generated_box(
            &ctx,
            PseudoSlot::After,
            owner_resolved,
            owner_logical_align,
            calcs,
            dep_recorder.as_deref_mut(),
            &mut viewport_used,
        )?
    } else {
        None
    };
    let placeholder =
        if intrinsic == Intrinsic::TextInput && mask.contains(PseudoElementMask::PLACEHOLDER) {
            resolve_placeholder_visual(
                &ctx,
                owner_resolved,
                owner_logical_align,
                dep_recorder.as_deref_mut(),
                &mut viewport_used,
            )?
        } else {
            None
        };
    let selection = if mask.contains(PseudoElementMask::SELECTION) {
        resolve_selection_visual(&ctx, dep_recorder, &mut viewport_used)?
    } else {
        None
    };

    if before.is_none()
        && after.is_none()
        && placeholder.is_none()
        && selection.is_none()
        && viewport_used.is_empty()
    {
        return Ok(None);
    }
    Ok(Some(ResolvedPseudos {
        before,
        after,
        placeholder,
        selection,
        viewport_used,
    }))
}

/// 将 `::placeholder` 与 `::selection` 覆写并入稀疏 `Option<Arc<PaintVisuals>>`。
pub(super) fn merge_pseudo_paint_visuals(
    paint_visuals: &mut Option<Arc<PaintVisuals>>,
    placeholder: Option<PlaceholderVisual>,
    selection: Option<SelectionVisual>,
) {
    if placeholder.is_none() && selection.is_none() {
        return;
    }
    let pv = paint_visuals.get_or_insert_with(|| Arc::new(PaintVisuals::default()));
    let inner = Arc::make_mut(pv);
    inner.placeholder_visual = placeholder;
    inner.selection_visual = selection;
}

fn resolve_generated_box(
    ctx: &PseudoResolveCtx<'_>,
    slot: PseudoSlot,
    owner_resolved: ResolvedStyle,
    owner_logical_align: TextAlignVal,
    calcs: &mut CalcArena,
    dep_recorder: Option<&mut MatchDepRecorder>,
    viewport_used: &mut ViewportUseFlags,
) -> Result<Option<ResolvedPseudoBox>, SceneError> {
    let out = ctx.run(slot.to_cascade(), dep_recorder)?;
    *viewport_used |= out.viewport_used;
    // CSS Generated Content：仅当 `content` 为文本值（含空串 `""`）且 `display != none` 时生成盒。
    let ContentVal::Text(content_text) = &out.style.props.content_val else {
        return Ok(None);
    };
    let content_text = content_text.to_string();
    if out.style.layout.display == DisplayVal::None {
        return Ok(None);
    }

    let mut style = container_style();
    style.direction = taffy_direction(owner_resolved.direction());
    let mut resolved = ResolvedStyle::initial();
    resolved.direction = owner_resolved.direction();
    resolved.visibility = owner_resolved.visibility;
    // 仅复制 CSS 继承排版字段，显式重置非继承 `decoration`/`line_clamp`/`text_overflow`，
    // 并保留源元素物理化前的逻辑 `align`，以便伪元素自身覆盖 `direction` 时重新解析。
    resolved.text = owner_resolved.text;
    resolved.text.align = owner_logical_align;
    resolved.text.decoration = TextDecoration::None;
    resolved.text.line_clamp = None;
    resolved.text.text_overflow = TextOverflowVal::Clip;
    resolved.text_color = owner_resolved.text_color;
    let mut ignored_cursor = None;

    let (cascade_transform, paint_visuals, order) = overlay_computed_style(
        &out,
        ctx.primary_computed.props.direction,
        None,
        calcs,
        &mut style,
        &mut resolved,
        &mut ignored_cursor,
    );
    let pseudo_logical_align = resolved.text.align;
    resolved.text.direction = resolved.direction();
    resolved.text.align = physical_text_align(resolved.text.align, resolved.direction());
    apply_effective_contain_and_overflow(&mut style, resolved);
    let pre_gutter_box = super::scroll_snap::apply_scrollbar_gutter_to_taffy(
        &mut style,
        resolved,
        paint_visuals.as_deref(),
        calcs,
    );

    Ok(Some(ResolvedPseudoBox {
        computed: Arc::new(out.style),
        written_explicit: out.written_explicit.without(out.inherited_forwarded),
        owner_logical_align: pseudo_logical_align,
        style,
        pre_gutter_box,
        order,
        resolved,
        cascade_transform,
        paint_visuals,
        text: content_text,
    }))
}

struct InlinePseudoVisualFields {
    color: Option<Color>,
    background_color: Option<DynamicColorOverride>,
    text_shadows_explicit: bool,
    text_shadows: Option<Arc<[TextShadowLayer]>>,
    text_decoration_line: Option<TextDecorationLineFlags>,
    text_decoration_color: DynamicColorOverride,
    text_decoration_style: Option<TextDecorationStyleVal>,
    text_decoration_thickness: Option<TextDecorationThicknessVal>,
    text_underline_offset: Option<LengthPercentageOrAuto>,
}

impl InlinePseudoVisualFields {
    fn extract(
        out: &ResolveOutput,
        raw_exp: WrittenProperties,
        exp: WrittenProperties,
        primary_computed: &ComputedStyle,
    ) -> Self {
        let color = exp
            .contains(StandardProperty::Color)
            .then_some(Color::Literal(out.style.text.color.0));
        let background_color = raw_exp
            .contains(StandardProperty::BackgroundColor)
            .then(|| {
                dynamic_color_from_computed(
                    &out.style,
                    StandardProperty::BackgroundColor,
                    out.style.paint.background_color,
                )
            });
        let text_shadows_explicit = exp.contains(StandardProperty::TextShadow)
            || (exp.contains(StandardProperty::Color)
                && primary_computed.has_current_color_expr(StandardProperty::TextShadow));
        let text_shadows = if text_shadows_explicit {
            out.style
                .paint
                .text_shadow
                .as_ref()
                .filter(|s| !s.is_empty())
                .cloned()
        } else {
            None
        };
        let text_decoration_color = if exp.contains(StandardProperty::TextDecorationColor) {
            dynamic_color_from_computed(
                &out.style,
                StandardProperty::TextDecorationColor,
                out.style.text.text_decoration_color,
            )
        } else {
            DynamicColorOverride::Inherit
        };
        Self {
            color,
            background_color,
            text_shadows_explicit,
            text_shadows,
            text_decoration_line: exp
                .contains(StandardProperty::TextDecorationLine)
                .then_some(out.style.text.text_decoration_line),
            text_decoration_color,
            text_decoration_style: exp
                .contains(StandardProperty::TextDecorationStyle)
                .then_some(out.style.text.text_decoration_style),
            text_decoration_thickness: exp
                .contains(StandardProperty::TextDecorationThickness)
                .then_some(out.style.text.text_decoration_thickness),
            text_underline_offset: exp
                .contains(StandardProperty::TextUnderlineOffset)
                .then_some(out.style.text.text_underline_offset),
        }
    }

    fn is_empty(&self) -> bool {
        self.color.is_none()
            && self.background_color.is_none()
            && !self.text_shadows_explicit
            && self.text_decoration_line.is_none()
            && self.text_decoration_color == DynamicColorOverride::Inherit
            && self.text_decoration_style.is_none()
            && self.text_decoration_thickness.is_none()
            && self.text_underline_offset.is_none()
    }
}

fn resolve_placeholder_visual(
    ctx: &PseudoResolveCtx<'_>,
    owner_resolved: ResolvedStyle,
    owner_logical_align: TextAlignVal,
    dep_recorder: Option<&mut MatchDepRecorder>,
    viewport_used: &mut ViewportUseFlags,
) -> Result<Option<PlaceholderVisual>, SceneError> {
    let out = ctx.run(CascadePseudoElement::Placeholder, dep_recorder)?;
    *viewport_used |= out.viewport_used;
    let raw_exp = out.written_explicit;
    if raw_exp.is_empty() {
        return Ok(None);
    }
    let exp = raw_exp.without(out.inherited_forwarded);
    let has_typo_override = INLINE_PSEUDO_TYPO_PROPS.iter().any(|&p| exp.contains(p));
    let text_style = has_typo_override.then(|| {
        let mut r = owner_resolved;
        r.text.align = owner_logical_align;
        overlay_typography(&out, &mut r);
        if exp.contains(StandardProperty::Direction) {
            r.direction = match out.style.props.direction {
                CascadeDirection::Ltr => Direction::Ltr,
                CascadeDirection::Rtl => Direction::Rtl,
            };
        }
        r.text.direction = r.direction();
        r.text.align = physical_text_align(r.text.align, r.direction());
        r.text_style()
    });
    let opacity = if raw_exp.contains(StandardProperty::Opacity) {
        out.style.paint.opacity.to_f32().clamp(0.0, 1.0)
    } else {
        1.0
    };
    let f = InlinePseudoVisualFields::extract(&out, raw_exp, exp, ctx.primary_computed);
    if f.is_empty() && (opacity - 1.0).abs() < f32::EPSILON && text_style.is_none() {
        return Ok(None);
    }
    Ok(Some(PlaceholderVisual {
        color: f.color,
        background_color: f.background_color,
        opacity,
        text_style,
        text_shadows_explicit: f.text_shadows_explicit,
        text_shadows: f.text_shadows,
        text_decoration_line: f.text_decoration_line,
        text_decoration_color: f.text_decoration_color,
        text_decoration_style: f.text_decoration_style,
        text_decoration_thickness: f.text_decoration_thickness,
        text_underline_offset: f.text_underline_offset,
    }))
}

fn resolve_selection_visual(
    ctx: &PseudoResolveCtx<'_>,
    dep_recorder: Option<&mut MatchDepRecorder>,
    viewport_used: &mut ViewportUseFlags,
) -> Result<Option<SelectionVisual>, SceneError> {
    let out = ctx.run(CascadePseudoElement::Selection, dep_recorder)?;
    *viewport_used |= out.viewport_used;
    let raw_exp = out.written_explicit;
    if raw_exp.is_empty() {
        return Ok(None);
    }
    let exp = raw_exp.without(out.inherited_forwarded);
    let f = InlinePseudoVisualFields::extract(&out, raw_exp, exp, ctx.primary_computed);
    if f.is_empty() {
        return Ok(None);
    }
    Ok(Some(SelectionVisual {
        background_color: f.background_color,
        color: f.color,
        text_shadows_explicit: f.text_shadows_explicit,
        text_shadows: f.text_shadows,
        text_decoration_line: f.text_decoration_line,
        text_decoration_color: f.text_decoration_color,
        text_decoration_style: f.text_decoration_style,
        text_decoration_thickness: f.text_decoration_thickness,
        text_underline_offset: f.text_underline_offset,
    }))
}

/// 在 Taffy 树中新建一个 `::before` 或 `::after` 合成节点（含可选文本叶节点）。
pub(super) fn create_pseudo_taffy_node(
    tree: &mut CalcTaffyTree<TextContext>,
    meta: &mut HashMap<TaffyNodeId, NodeMeta>,
    owner_id: NodeId,
    slot: PseudoSlot,
    spec: ResolvedPseudoBox,
    viewport_size: SizeContext,
) -> Result<PseudoNodeEntry, SceneError> {
    let text_node = if spec.text.is_empty() {
        None
    } else {
        let context = TextContext::new(spec.text.clone(), spec.resolved.text_style());
        let leaf = tree
            .new_leaf_with_context(text_leaf_style(), context.clone())
            .map_err(layout_error)?;
        meta.insert(leaf, NodeMeta::text_leaf(context, None, 0, viewport_size));
        Some(leaf)
    };
    let box_node = match text_node {
        Some(leaf) => tree
            .new_with_children(spec.style.clone(), &[leaf])
            .map_err(layout_error)?,
        None => tree
            .new_with_children(spec.style.clone(), &[])
            .map_err(layout_error)?,
    };
    if spec.order != 0 {
        tree.set_order(box_node, spec.order).map_err(layout_error)?;
    }
    if spec.resolved.establishes_abs_cb() || !spec.resolved.contain().is_none() {
        tree.set_layout_roles(
            box_node,
            spec.resolved.establishes_fixed_cb(),
            spec.resolved.establishes_abs_cb(),
            spec.resolved.contain(),
        )
        .map_err(layout_error)?;
    }
    meta.insert(
        box_node,
        NodeMeta {
            kind: Kind::Pseudo(owner_id, slot),
            snapshot_key: None,
            intrinsic: None,
            style: Some(spec.style.clone()),
            order: spec.order,
            text: None,
            resolved: Some(spec.resolved),
            cascade_transform: spec.cascade_transform.clone(),
            paint_visuals: spec.paint_visuals.clone(),
            computed: Some(Arc::clone(&spec.computed)),
            target_computed: Some(spec.computed),
            target_style: Some(spec.style),
            pre_gutter_box: spec.pre_gutter_box,
            target_order: spec.order,
            target_text: None,
            target_resolved: Some(spec.resolved),
            target_cascade_transform: spec.cascade_transform,
            target_paint_visuals: spec.paint_visuals,
            written_explicit: spec.written_explicit,
            intrinsic_aspect_ratio: None,
            owner_logical_align: spec.owner_logical_align,
            logical_parent: None,
            child_index: 0,
            icon: None,
            image: None,
            cursor: None,
            cursor_control: false,
            slide: None,
            hit_transparent: true,
            child_keys: Vec::new(),
            size_context: viewport_size,
        },
    );
    Ok(PseudoNodeEntry {
        box_node,
        text_node,
        text_content: spec.text,
    })
}

impl RetainedLayout {
    /// 读取指定源元素 Taffy 节点下挂接的伪元素盒节点（若存在）。
    pub(super) fn pseudo_box_node(
        &self,
        owner_node: TaffyNodeId,
        slot: PseudoSlot,
    ) -> Option<TaffyNodeId> {
        self.pseudo_nodes
            .get(&(owner_node, slot))
            .map(|entry| entry.box_node)
    }

    /// 源元素被 `delta.removed()` 删除时，同步清理其合成伪元素 Taffy 节点与元数据，杜绝泄露。
    pub(super) fn remove_pseudo_nodes_for(
        &mut self,
        owner_node: TaffyNodeId,
        removed_nodes: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        for slot in [PseudoSlot::Before, PseudoSlot::After] {
            if let Some(entry) = self.pseudo_nodes.remove(&(owner_node, slot)) {
                if let Some(leaf) = entry.text_node {
                    removed_nodes.insert(leaf);
                    self.meta.remove(&leaf);
                    self.tree.remove(leaf).map_err(layout_error)?;
                }
                removed_nodes.insert(entry.box_node);
                self.meta.remove(&entry.box_node);
                self.tree.remove(entry.box_node).map_err(layout_error)?;
            }
        }
        Ok(())
    }

    /// 增量同步单个源元素的 `::before` 与 `::after` 合成 Taffy 子节点。
    ///
    /// - 仅绘制属性变化时就地更新 `NodeMeta`，不弄脏 Taffy 几何；
    /// - 伪元素出现/消失或样式/文本/排序变化时精确更新子节点顺序并标脏受影响节点。
    pub(super) fn sync_pseudo_children(
        &mut self,
        owner_node: TaffyNodeId,
        owner_id: NodeId,
        fresh_before: Option<ResolvedPseudoBox>,
        fresh_after: Option<ResolvedPseudoBox>,
        viewport_size: SizeContext,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        let old_before = self.pseudo_box_node(owner_node, PseudoSlot::Before);
        let old_after = self.pseudo_box_node(owner_node, PseudoSlot::After);
        if old_before.is_none()
            && old_after.is_none()
            && fresh_before.is_none()
            && fresh_after.is_none()
        {
            return Ok(());
        }

        let mut to_remove: Vec<PseudoNodeEntry> = Vec::new();
        let new_before = self.reconcile_pseudo_slot(
            owner_node,
            owner_id,
            PseudoSlot::Before,
            fresh_before,
            viewport_size,
            invalidated,
            &mut to_remove,
        )?;
        let new_after = self.reconcile_pseudo_slot(
            owner_node,
            owner_id,
            PseudoSlot::After,
            fresh_after,
            viewport_size,
            invalidated,
            &mut to_remove,
        )?;

        if old_before != new_before || old_after != new_after {
            self.last_layout_was_full = true;
            let current = self.tree.children(owner_node).map_err(layout_error)?;
            let mut next = Vec::with_capacity(current.len() + 2);
            if let Some(before_node) = new_before {
                next.push(before_node);
            }
            for child in current {
                if Some(child) != old_before && Some(child) != old_after {
                    next.push(child);
                }
            }
            if let Some(after_node) = new_after {
                next.push(after_node);
            }
            self.tree
                .set_children(owner_node, &next)
                .map_err(layout_error)?;
            for entry in to_remove {
                if let Some(leaf) = entry.text_node {
                    self.meta.remove(&leaf);
                    self.tree.remove(leaf).map_err(layout_error)?;
                }
                self.meta.remove(&entry.box_node);
                self.tree.remove(entry.box_node).map_err(layout_error)?;
            }
            invalidate(&self.tree, self.root, owner_node, invalidated);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn reconcile_pseudo_slot(
        &mut self,
        owner_node: TaffyNodeId,
        owner_id: NodeId,
        slot: PseudoSlot,
        fresh: Option<ResolvedPseudoBox>,
        viewport_size: SizeContext,
        invalidated: &mut HashSet<TaffyNodeId>,
        to_remove: &mut Vec<PseudoNodeEntry>,
    ) -> Result<Option<TaffyNodeId>, SceneError> {
        let key = (owner_node, slot);
        match (self.pseudo_nodes.get(&key).cloned(), fresh) {
            (None, None) => Ok(None),
            (None, Some(spec)) => {
                let entry = create_pseudo_taffy_node(
                    &mut self.tree,
                    &mut self.meta,
                    owner_id,
                    slot,
                    spec,
                    viewport_size,
                )?;
                let box_node = entry.box_node;
                self.pseudo_nodes.insert(key, entry);
                self.target_layout_dirty = true;
                Ok(Some(box_node))
            }
            (Some(_), None) => {
                if let Some(removed) = self.pseudo_nodes.remove(&key) {
                    to_remove.push(removed);
                }
                self.target_layout_dirty = true;
                Ok(None)
            }
            (Some(mut entry), Some(spec)) => {
                let box_node = entry.box_node;
                let (style_changed, order_changed) =
                    self.meta.get(&box_node).map_or((true, true), |m| {
                        (m.style.as_ref() != Some(&spec.style), m.order != spec.order)
                    });
                if style_changed {
                    self.tree
                        .set_style(box_node, spec.style.clone())
                        .map_err(layout_error)?;
                    invalidate(&self.tree, self.root, box_node, invalidated);
                }
                if order_changed
                    && self
                        .tree
                        .set_order(box_node, spec.order)
                        .map_err(layout_error)?
                {
                    invalidate(&self.tree, self.root, owner_node, invalidated);
                }
                if self
                    .tree
                    .set_layout_roles(
                        box_node,
                        spec.resolved.establishes_fixed_cb(),
                        spec.resolved.establishes_abs_cb(),
                        spec.resolved.contain(),
                    )
                    .map_err(layout_error)?
                {
                    invalidate(&self.tree, self.root, box_node, invalidated);
                }
                // 同步内部文本叶节点
                let next_text_node = match (entry.text_node, spec.text.is_empty()) {
                    (None, true) => None,
                    (None, false) => {
                        let context =
                            TextContext::new(spec.text.clone(), spec.resolved.text_style());
                        let leaf = self
                            .tree
                            .new_leaf_with_context(text_leaf_style(), context.clone())
                            .map_err(layout_error)?;
                        self.meta
                            .insert(leaf, NodeMeta::text_leaf(context, None, 0, viewport_size));
                        self.tree
                            .set_children(box_node, &[leaf])
                            .map_err(layout_error)?;
                        invalidate(&self.tree, self.root, box_node, invalidated);
                        self.target_layout_dirty = true;
                        Some(leaf)
                    }
                    (Some(leaf), true) => {
                        self.tree
                            .set_children(box_node, &[])
                            .map_err(layout_error)?;
                        self.meta.remove(&leaf);
                        self.tree.remove(leaf).map_err(layout_error)?;
                        invalidate(&self.tree, self.root, box_node, invalidated);
                        self.target_layout_dirty = true;
                        None
                    }
                    (Some(leaf), false) => {
                        let desired =
                            TextContext::new(spec.text.clone(), spec.resolved.text_style());
                        let equal = self.tree.get_node_context(leaf).is_some_and(|cur| {
                            cur.text == desired.text && cur.style == desired.style
                        });
                        if !equal {
                            self.tree
                                .set_node_context(leaf, Some(desired.clone()))
                                .map_err(layout_error)?;
                            invalidate(&self.tree, self.root, leaf, invalidated);
                        }
                        if let Some(m) = self.meta.get_mut(&leaf) {
                            if m.target_text.as_ref() != Some(&desired) {
                                self.target_layout_dirty = true;
                            }
                            m.text = Some(desired.clone());
                            m.target_text = Some(desired);
                        }
                        Some(leaf)
                    }
                };
                if let Some(m) = self.meta.get_mut(&box_node) {
                    if m.target_style.as_ref() != Some(&spec.style)
                        || m.target_order != spec.order
                        || m.target_resolved.map(ResolvedStyle::layout_containment_key)
                            != Some(spec.resolved.layout_containment_key())
                    {
                        self.target_layout_dirty = true;
                    }
                    m.style = Some(spec.style.clone());
                    m.order = spec.order;
                    m.resolved = Some(spec.resolved);
                    m.cascade_transform = spec.cascade_transform.clone();
                    m.paint_visuals = spec.paint_visuals.clone();
                    m.computed = Some(Arc::clone(&spec.computed));
                    m.target_computed = Some(spec.computed);
                    m.target_style = Some(spec.style);
                    m.pre_gutter_box = spec.pre_gutter_box;
                    m.target_order = spec.order;
                    m.target_resolved = Some(spec.resolved);
                    m.target_cascade_transform = spec.cascade_transform;
                    m.target_paint_visuals = spec.paint_visuals;
                    m.written_explicit = spec.written_explicit;
                    m.owner_logical_align = spec.owner_logical_align;
                    m.size_context = viewport_size;
                }
                entry.text_node = next_text_node;
                entry.text_content = spec.text;
                self.pseudo_nodes.insert(key, entry);
                Ok(Some(box_node))
            }
        }
    }

    /// 校验 `@container` 第二次布局后伪元素盒是否达到固定点（用于条件循环检测）。
    pub(super) fn pseudo_box_matches(
        &self,
        owner_node: TaffyNodeId,
        slot: PseudoSlot,
        fresh: Option<&ResolvedPseudoBox>,
    ) -> bool {
        match (self.pseudo_nodes.get(&(owner_node, slot)), fresh) {
            (None, None) => true,
            (Some(entry), Some(spec)) => {
                let Some(meta) = self.meta.get(&entry.box_node) else {
                    return false;
                };
                entry.text_content == spec.text
                    && meta.target_style.as_ref() == Some(&spec.style)
                    && meta.target_order == spec.order
                    && meta.target_resolved == Some(spec.resolved)
                    && meta.target_cascade_transform == spec.cascade_transform
                    && meta.target_paint_visuals == spec.paint_visuals
            }
            _ => false,
        }
    }
}

/// 发射单个 `::before` 或 `::after` 合成盒到 [`Scene::pseudo_elements`] 与 [`CollectedTree`]。
///
/// 伪元素绝不进入 [`Scene::elements`] 或 [`Scene::visible`]，从而结构性保证零命中与零 UIA 暴露；
/// 但通过属性树与 [`CollectedNode`] 完整参与 CSS 2.2 Appendix E 层叠、组不透明度与 `clip-path`。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_pseudo_node(
    layout_state: &RetainedLayout,
    motion: &mut Motion,
    env: &SceneEnv,
    node: TaffyNodeId,
    owner_id: NodeId,
    slot: PseudoSlot,
    origin: Point,
    content_origin: Point,
    clip: Rect,
    parent_tid: TransformId,
    parent_local_offset: Point,
    target_parent: super::layout_overlay::TargetParentFrame,
    parent_clip_id: ClipId,
    parent_effect_id: EffectId,
    parent_is_flex_or_grid: bool,
    is_floated: bool,
    inherited_disabled: bool,
    propagated_decorations: &[super::text_decoration::PropagatedDecorationSpec],
    shaper: &mut TextShaper,
    scene: &mut Scene,
    collected: &mut CollectedTree,
    layer: SceneLayer,
) -> Result<Option<u32>, SceneError> {
    let layout = layout_state.tree.layout(node).map_err(layout_error)?;
    let rect = Rect::new(
        origin.x + layout.location.x,
        origin.y + layout.location.y,
        layout.size.width,
        layout.size.height,
    );
    let content_rect = Rect::new(
        content_origin.x + layout.location.x,
        content_origin.y + layout.location.y,
        layout.size.width,
        layout.size.height,
    );
    let local_rect = Rect::new(0.0, 0.0, layout.size.width, layout.size.height);
    let meta = layout_state
        .meta
        .get(&node)
        .ok_or_else(|| SceneError::Layout {
            message: String::from("a laid-out pseudo-element node has no retained metadata"),
        })?;
    if meta
        .style
        .as_ref()
        .is_some_and(|s| s.display == taffy::prelude::Display::None)
    {
        return Ok(None);
    }
    let _ = (motion, env);
    let resolved = meta.resolved.ok_or_else(|| SceneError::Layout {
        message: String::from("a laid-out pseudo-element has no resolved style"),
    })?;
    let computed = meta
        .computed
        .clone()
        .or_else(|| meta.target_computed.clone())
        .unwrap_or_else(|| Arc::new(ComputedStyle::default()));
    let target_resolved = meta.target_resolved.unwrap_or(resolved);
    let cascade_transform = meta.cascade_transform.clone();
    let target_cascade_transform = meta.target_cascade_transform.clone();
    let paint_visuals = meta.paint_visuals.clone();
    let target_paint_visuals = meta.target_paint_visuals.clone();

    let local_ref_box = transform_reference_box(local_rect, layout, paint_visuals.as_deref());
    let local_origin = compute_transform_origin(local_ref_box, paint_visuals.as_deref());
    let own_local = SampledTransform::from_pair(resolved.transform(), cascade_transform)
        .to_matrix(local_ref_box, local_origin);
    let target_box = layout_state.target_layout_rects.get(&node).copied();
    let target_rect = target_box.map(|tb| tb.rect);
    let target_local_rect =
        target_rect.map_or(local_rect, |r| Rect::new(0.0, 0.0, r.width, r.height));
    let target_ref_box = super::paint_visuals::transform_reference_box_with_insets(
        target_local_rect,
        target_box.map_or(layout.border, |tb| tb.border),
        target_box.map_or(layout.padding, |tb| tb.padding),
        target_paint_visuals.as_deref(),
    );
    let target_local_origin =
        compute_transform_origin(target_ref_box, target_paint_visuals.as_deref());
    let target_own_local =
        SampledTransform::from_pair(target_resolved.transform(), target_cascade_transform)
            .to_matrix(target_ref_box, target_local_origin);
    let has_declared_transform =
        resolved.has_declared_transform() || target_resolved.has_declared_transform();

    let pos_in_parent = Point::new(
        parent_local_offset.x + layout.location.x,
        parent_local_offset.y + layout.location.y,
    );
    let target_pos_in_parent = target_rect.map_or_else(
        || {
            Point::new(
                target_parent.offset.x + layout.location.x,
                target_parent.offset.y + layout.location.y,
            )
        },
        |r| Point::new(target_parent.offset.x + r.x, target_parent.offset.y + r.y),
    );
    let (self_tid, self_local_offset) = if !own_local.is_identity()
        || !target_own_local.is_identity()
        || target_parent.tid != parent_tid
        || target_pos_in_parent != pos_in_parent
        || has_declared_transform
    {
        let shift = PaintMatrix::translate(pos_in_parent.x, pos_in_parent.y);
        let target_shift = PaintMatrix::translate(target_pos_in_parent.x, target_pos_in_parent.y);
        let pt = Arc::make_mut(&mut scene.property_trees);
        let tid = pt.transforms.push_with_target_parent(
            parent_tid,
            target_parent.tid,
            Some(owner_id),
            shift.then(own_local),
            target_shift.then(target_own_local),
            has_declared_transform,
            false,
            false,
        );
        (tid, Point::ZERO)
    } else {
        (parent_tid, pos_in_parent)
    };

    let own_clip_path =
        resolve_element_clip_path(local_rect, layout, resolved, paint_visuals.as_deref());
    let is_positioned = meta
        .style
        .as_ref()
        .is_some_and(|s| s.position != taffy::prelude::Position::Static);
    let z_index = resolved.z_index();
    let (self_effect_id, creates_stacking_context) = super::property_tree::push_element_effect(
        &mut scene.property_trees,
        parent_effect_id,
        EffectGroupKey::Element(PaintKey::Pseudo(owner_id, slot)),
        self_tid,
        self_local_offset,
        parent_clip_id,
        local_rect,
        layout,
        resolved,
        paint_visuals.as_deref(),
        own_clip_path.clone(),
        has_declared_transform,
        false,
        is_positioned,
        parent_is_flex_or_grid,
    );
    let owns_effect = creates_stacking_context;
    let self_clip_id = if let Some(cp) = own_clip_path {
        let pt = Arc::make_mut(&mut scene.property_trees);
        pt.clips.push(
            &pt.transforms,
            parent_clip_id,
            self_tid,
            self_local_offset,
            ClipShape::ClipPath(cp),
            true,
            Some(self_effect_id),
        )
    } else {
        parent_clip_id
    };

    let world_mat = scene
        .property_trees
        .transforms
        .world_with_offset(self_tid, self_local_offset);
    let has_filter_outset = scene
        .property_trees
        .effects
        .has_ancestor_filter_outset(self_effect_id);
    let paint_clip_empty = if has_filter_outset {
        scene.property_trees.clips.get(ClipId::ROOT).is_empty
    } else {
        scene.property_trees.clips.get(self_clip_id).is_empty
    };

    let css_visible = resolved.is_css_visible();
    let out_of_flow = meta.style.as_ref().is_some_and(|s| {
        matches!(
            s.position,
            taffy::prelude::Position::Absolute | taffy::prelude::Position::Fixed
        )
    });
    let active_propagated = if out_of_flow
        || paint_visuals
            .as_deref()
            .is_some_and(|v| v.text_decoration_stop)
    {
        &[][..]
    } else {
        propagated_decorations
    };
    let mut local_runs: Vec<TextRun> = Vec::new();
    let mut local_decorations: Vec<(DecorationKind, Rect)> = Vec::new();
    let mut local_propagated = Vec::new();
    let mut text_content = String::new();
    let children = layout_state.tree.children(node).map_err(layout_error)?;
    for child in &children {
        if layout_state.meta.get(child).map(|m| m.kind) != Some(Kind::Text) {
            continue;
        }
        let Some(context) = layout_state.tree.get_node_context(*child) else {
            continue;
        };
        text_content.push_str(&context.text);
        if !css_visible || paint_clip_empty {
            continue;
        }
        let child_layout = layout_state.tree.layout(*child).map_err(layout_error)?;
        let child_local = Rect::new(
            child_layout.location.x,
            child_layout.location.y,
            child_layout.size.width,
            child_layout.size.height,
        );
        let child_vis_local = expand_for_text_overflow_effects(
            child_local,
            paint_visuals.as_deref(),
            active_propagated,
            context.style,
            false,
        );
        if !scene.property_trees.rect_paint_visible(
            world_mat.map_rect(child_vis_local),
            self_clip_id,
            self_effect_id,
        ) {
            continue;
        }
        let shaped = shaper.shape(&context.text, child_local.width, context.style);
        let text_origin = Point::new(child_local.x, child_local.y);
        local_runs.extend(crate::text::runs(
            &shaped,
            text_origin,
            context.style.font_smoothing,
        ));
        local_decorations.extend(text_decorations(
            context.style,
            paint_visuals.as_deref(),
            &shaped,
            text_origin,
        ));
        local_propagated.extend(super::text_decoration::materialize_propagated_decorations(
            active_propagated,
            context.style.size,
            &shaped,
            text_origin,
        ));
    }

    let outline_extent = if resolved.outline_width() > 0.0 {
        (resolved.outline_offset() + resolved.outline_width()).max(0.0)
    } else {
        0.0
    };
    let (local_ink_bounds, local_bounds) = paint_bounds(
        local_rect,
        &local_runs,
        &local_decorations,
        &local_propagated,
        None,
        None,
        outline_extent,
        resolved,
        paint_visuals.as_deref(),
        false,
    );
    let paint_bounds_world = world_mat.map_rect(local_bounds);
    let ink_world = world_mat.map_rect(local_ink_bounds);
    let visual_bounds = world_mat.map_rect(local_rect);
    let world_paint_bounds = compute_world_paint_bounds(
        &scene.property_trees.transforms,
        &scene.property_trees.clips,
        self_tid,
        self_local_offset,
        self_clip_id,
        local_bounds,
    );
    let scene_runs = translated_runs(&local_runs, Point::new(rect.x, rect.y));
    Arc::make_mut(&mut scene.pseudo_elements).push(PseudoSceneElement {
        owner: owner_id,
        slot,
        rect,
        clip,
        content_rect,
        paint_bounds: paint_bounds_world,
        computed,
        resolved,
        layer,
        text: scene_runs,
        text_content,
    });

    let visible = css_visible
        && !paint_clip_empty
        && (scene
            .property_trees
            .rect_paint_visible(visual_bounds, self_clip_id, self_effect_id)
            || scene
                .property_trees
                .rect_paint_visible(ink_world, self_clip_id, self_effect_id));
    let paint_element = visible.then(|| {
        Arc::new(PaintElement {
            paint_key: PaintKey::Pseudo(owner_id, slot),
            id: owner_id,
            rect: local_rect,
            bounds: local_bounds,
            visual: Visual::Text,
            resolved,
            paint_visuals,
            padding: [
                layout.padding.top,
                layout.padding.right,
                layout.padding.bottom,
                layout.padding.left,
            ],
            disabled: inherited_disabled,
            hovered: false,
            pointer_pressed: false,
            is_placeholder_text: false,
            selection_paint: super::paint_record::SelectionPaintMode::Hidden,
            decorations: local_decorations,
            propagated_decorations: local_propagated,
            text: super::paint_record::text_runs_arc(local_runs),
            caret: None,
            caret_clamp_x: None,
            icon: None,
            image: None,
            foreground_hit_rects: Vec::new(),
            window_frame_overlay: false,
            checkbox_native_indicator: false,
        })
    });
    let has_filter_op = paint_element.as_deref().is_some_and(element_has_filter_op);
    let tree_order = collected.alloc_order();
    let idx = collected.push_node(CollectedNode {
        paint_key: PaintKey::Pseudo(owner_id, slot),
        owner_id,
        scene_element_idx: None,
        hit_visible: false,
        paint_element,
        has_filter_op,
        transform_id: self_tid,
        local_offset: self_local_offset,
        self_clip_id,
        effect_id: self_effect_id,
        owns_effect,
        creates_stacking_context,
        is_positioned,
        is_floated,
        z_index,
        tree_order,
        scrollbars: Vec::new(),
        children: Vec::new(),
        world_paint_bounds,
    });
    Ok(Some(idx))
}

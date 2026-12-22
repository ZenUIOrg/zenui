//! 为 [`super::CalcTaffyView`] 封装带包含块裁决的 `taffy::Style` 只读视图。
//!
//! Taffy 的 Grid OOF 静态定位（`compute_grid_layout`）与 `compute_oof_layout` 统一以
//! [`CoreStyle::is_containing_block`] 作为唯一包含块政策入口；通过零拷贝包装覆盖该方法，
//! 使静态定位节点上的 `transform` / `filter` / `backdrop-filter` / `contain: layout | paint`
//! 与 `will-change` 包含块语义对网格区域静态定位与 OOF 认领完全可见且零分叉。

use super::CalcArena;
use taffy::geometry::Point;
use taffy::prelude::{
    AlignContent, AlignItems, BoxSizing, Dimension, FlexDirection, FlexWrap, JustifyContent,
    LengthPercentage, LengthPercentageAuto, Position, Rect, Size, Style,
};
use taffy::style::{
    BlockContainerStyle, BoxGenerationMode, Contain, ContainingBlockClaims, CoreStyle,
    Direction as TaffyDirection, FlexboxContainerStyle, GridAutoFlow, GridContainerStyle, Overflow,
    TextAlign,
};
use taffy::util::{MaybeMath, MaybeResolve, ResolveOrZero};
use taffy::{LayoutInput, SizingMode};

/// 携带 ZenUI 包含块声明（`absolute` / `fixed`）的 `taffy::Style` 零拷贝借用包装。
#[derive(Clone, Copy)]
pub(super) struct NodeStyleRef<'a> {
    style: &'a Style,
    claims: ContainingBlockClaims,
}

impl<'a> NodeStyleRef<'a> {
    #[inline(always)]
    pub(super) const fn new(style: &'a Style, claims: ContainingBlockClaims) -> Self {
        Self { style, claims }
    }

    #[inline(always)]
    pub(super) fn plain(style: &'a Style) -> Self {
        Self {
            style,
            claims: style.is_containing_block(),
        }
    }
}

impl CoreStyle for NodeStyleRef<'_> {
    type CustomIdent = String;

    #[inline(always)]
    fn box_generation_mode(&self) -> BoxGenerationMode {
        self.style.box_generation_mode()
    }

    #[inline(always)]
    fn is_block(&self) -> bool {
        self.style.is_block()
    }

    #[inline(always)]
    fn is_compressible_replaced(&self) -> bool {
        self.style.is_compressible_replaced()
    }

    #[inline(always)]
    fn is_replaced(&self) -> bool {
        self.style.is_replaced()
    }

    #[inline(always)]
    fn box_sizing(&self) -> BoxSizing {
        self.style.box_sizing()
    }

    #[inline(always)]
    fn direction(&self) -> TaffyDirection {
        self.style.direction()
    }

    #[inline(always)]
    fn overflow(&self) -> Point<Overflow> {
        self.style.overflow()
    }

    #[inline(always)]
    fn scrollbar_width(&self) -> f32 {
        self.style.scrollbar_width()
    }

    #[inline(always)]
    fn position(&self) -> Position {
        self.style.position()
    }

    #[inline(always)]
    fn inset(&self) -> Rect<LengthPercentageAuto> {
        self.style.inset()
    }

    #[inline(always)]
    fn is_containing_block(&self) -> ContainingBlockClaims {
        self.claims
    }

    #[inline(always)]
    fn size(&self) -> Size<Dimension> {
        self.style.size()
    }

    #[inline(always)]
    fn min_size(&self) -> Size<LengthPercentageAuto> {
        self.style.min_size()
    }

    #[inline(always)]
    fn max_size(&self) -> Size<LengthPercentageAuto> {
        self.style.max_size()
    }

    #[inline(always)]
    fn aspect_ratio(&self) -> Option<f32> {
        self.style.aspect_ratio()
    }

    #[inline(always)]
    fn margin(&self) -> Rect<LengthPercentageAuto> {
        self.style.margin()
    }

    #[inline(always)]
    fn padding(&self) -> Rect<LengthPercentage> {
        self.style.padding()
    }

    #[inline(always)]
    fn border(&self) -> Rect<LengthPercentage> {
        self.style.border()
    }

    #[inline(always)]
    fn contain(&self) -> Contain {
        self.style.contain()
    }
}

impl BlockContainerStyle for NodeStyleRef<'_> {
    #[inline(always)]
    fn text_align(&self) -> TextAlign {
        BlockContainerStyle::text_align(self.style)
    }

    #[inline(always)]
    fn align_content(&self) -> AlignContent {
        BlockContainerStyle::align_content(self.style)
    }

    #[inline(always)]
    fn justify_items(&self) -> AlignItems {
        BlockContainerStyle::justify_items(self.style)
    }
}

impl FlexboxContainerStyle for NodeStyleRef<'_> {
    #[inline(always)]
    fn flex_direction(&self) -> FlexDirection {
        FlexboxContainerStyle::flex_direction(self.style)
    }

    #[inline(always)]
    fn flex_wrap(&self) -> FlexWrap {
        FlexboxContainerStyle::flex_wrap(self.style)
    }

    #[inline(always)]
    fn flex_line_count(&self) -> u16 {
        FlexboxContainerStyle::flex_line_count(self.style)
    }

    #[inline(always)]
    fn gap(&self) -> Size<LengthPercentage> {
        FlexboxContainerStyle::gap(self.style)
    }

    #[inline(always)]
    fn align_content(&self) -> AlignContent {
        FlexboxContainerStyle::align_content(self.style)
    }

    #[inline(always)]
    fn align_items(&self) -> AlignItems {
        FlexboxContainerStyle::align_items(self.style)
    }

    #[inline(always)]
    fn justify_content(&self) -> JustifyContent {
        FlexboxContainerStyle::justify_content(self.style)
    }
}

impl GridContainerStyle for NodeStyleRef<'_> {
    type Repetition<'a>
        = <Style as GridContainerStyle>::Repetition<'a>
    where
        Self: 'a;

    type TemplateTrackList<'a>
        = <Style as GridContainerStyle>::TemplateTrackList<'a>
    where
        Self: 'a;

    type AutoTrackList<'a>
        = <Style as GridContainerStyle>::AutoTrackList<'a>
    where
        Self: 'a;

    type TemplateLineNames<'a>
        = <Style as GridContainerStyle>::TemplateLineNames<'a>
    where
        Self: 'a;

    type GridTemplateAreas<'a>
        = <Style as GridContainerStyle>::GridTemplateAreas<'a>
    where
        Self: 'a;

    #[inline(always)]
    fn grid_template_rows(&self) -> Option<Self::TemplateTrackList<'_>> {
        self.style.grid_template_rows()
    }

    #[inline(always)]
    fn grid_template_columns(&self) -> Option<Self::TemplateTrackList<'_>> {
        self.style.grid_template_columns()
    }

    #[inline(always)]
    fn grid_auto_rows(&self) -> Self::AutoTrackList<'_> {
        self.style.grid_auto_rows()
    }

    #[inline(always)]
    fn grid_auto_columns(&self) -> Self::AutoTrackList<'_> {
        self.style.grid_auto_columns()
    }

    #[inline(always)]
    fn grid_template_areas(&self) -> Option<Self::GridTemplateAreas<'_>> {
        self.style.grid_template_areas()
    }

    #[inline(always)]
    fn grid_template_area_row_count(&self) -> u16 {
        self.style.grid_template_area_row_count()
    }

    #[inline(always)]
    fn grid_template_area_column_count(&self) -> u16 {
        self.style.grid_template_area_column_count()
    }

    #[inline(always)]
    fn grid_template_column_names(&self) -> Option<Self::TemplateLineNames<'_>> {
        self.style.grid_template_column_names()
    }

    #[inline(always)]
    fn grid_template_row_names(&self) -> Option<Self::TemplateLineNames<'_>> {
        self.style.grid_template_row_names()
    }

    #[inline(always)]
    fn grid_auto_flow(&self) -> GridAutoFlow {
        self.style.grid_auto_flow()
    }

    #[inline(always)]
    fn gap(&self) -> Size<LengthPercentage> {
        GridContainerStyle::gap(self.style)
    }

    #[inline(always)]
    fn align_content(&self) -> AlignContent {
        GridContainerStyle::align_content(self.style)
    }

    #[inline(always)]
    fn justify_content(&self) -> JustifyContent {
        GridContainerStyle::justify_content(self.style)
    }

    #[inline(always)]
    fn align_items(&self) -> AlignItems {
        GridContainerStyle::align_items(self.style)
    }

    #[inline(always)]
    fn justify_items(&self) -> AlignItems {
        GridContainerStyle::justify_items(self.style)
    }
}

#[inline]
fn min_opt(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

#[inline]
fn max_opt(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

/// 补齐 Taffy `compute_block_layout` 对替换元素叶子传入 `known_dimensions = Size::NONE` 时跳过的尺寸约束。
///
/// Taffy 0.15.1 在块级布局中遇到 `item_is_compressible_replaced && !is_stretch` 会跳过
/// `max_size` 宽高比传递与 `width/height: stretch` 关键字解析，直接把 `Size::NONE` 交给
/// `compute_leaf_layout`；而 `compute_leaf_layout` 既不把 `aspect-ratio` 传递到 `max_size`，
/// 也不解析 `Dimension::stretch()`。在此对 `SizingMode::InherentSize` 下的替换叶子做单源归一化，
/// 保持 `width/height: auto` 不被拉伸的同时恢复 `aspect-ratio` 上下界传递与 `stretch` 关键字。
pub(super) fn normalize_replaced_leaf_input(
    mut inputs: LayoutInput,
    style: &Style,
    calcs: &CalcArena,
) -> LayoutInput {
    if !style.item_is_replaced
        || inputs.sizing_mode != SizingMode::InherentSize
        || (inputs.known_dimensions.width.is_some() && inputs.known_dimensions.height.is_some())
    {
        return inputs;
    }

    let resolve_calc = |val: *const (), basis: f32| calcs.resolve(val, basis);
    let parent_size = inputs.parent_size;
    let padding = style
        .padding
        .resolve_or_zero(parent_size.width, resolve_calc);
    let border = style
        .border
        .resolve_or_zero(parent_size.width, resolve_calc);
    let pb_sum = (padding + border).sum_axes();
    let box_adj = if style.box_sizing == BoxSizing::ContentBox {
        pb_sum
    } else {
        Size::ZERO
    };
    let aspect_ratio = style.aspect_ratio.filter(|&r| r.is_finite() && r > 0.0);

    // 仅当父布局算法未预填任何轴（如 block 布局传入 `Size::NONE`）时补解析 `stretch` 关键字，
    // 避免覆盖 Flexbox（如 `margin-top: auto` 抑制交叉轴拉伸）或 Grid/OOF 已裁决的结果。
    let stretch_from_parent =
        inputs.known_dimensions.width.is_none() && inputs.known_dimensions.height.is_none();
    let stretch_w =
        (stretch_from_parent && style.size.width.is_stretch() && parent_size.width.is_some())
            .then(|| inputs.available_space.width.into_option())
            .flatten();
    let stretch_h = (stretch_from_parent && style.size.height.is_stretch())
        .then(|| {
            let parent_h = parent_size.height?;
            let mt = style
                .margin
                .top
                .maybe_resolve(parent_size.width, resolve_calc)
                .unwrap_or(0.0);
            let mb = style
                .margin
                .bottom
                .maybe_resolve(parent_size.width, resolve_calc)
                .unwrap_or(0.0);
            Some((parent_h - mt - mb).max(0.0))
        })
        .flatten();

    let resolved_raw = style.size.maybe_resolve(parent_size, resolve_calc);
    let base = Size {
        width: inputs
            .known_dimensions
            .width
            .or_else(|| resolved_raw.width.map(|w| w + box_adj.width).or(stretch_w)),
        height: inputs.known_dimensions.height.or_else(|| {
            resolved_raw
                .height
                .map(|h| h + box_adj.height)
                .or(stretch_h)
        }),
    };
    if base.width.is_none() && base.height.is_none() {
        return inputs;
    }

    // CSS Sizing 4：仅当恰有一轴确定时，`aspect-ratio` 参与推导对侧轴并传递 min/max 约束；
    // 两轴均已显式确定时，保持各自声明的 min/max 不做跨轴传递。
    let ratio_active = aspect_ratio.is_some() && (base.width.is_some() != base.height.is_some());
    let with_ratio = match (aspect_ratio, ratio_active) {
        (Some(ratio), true) => match (base.width, base.height) {
            (Some(w), None) => Size {
                width: Some(w),
                height: Some((w - box_adj.width).max(0.0) / ratio + box_adj.height),
            },
            (None, Some(h)) => Size {
                width: Some((h - box_adj.height).max(0.0) * ratio + box_adj.width),
                height: Some(h),
            },
            _ => base,
        },
        _ => base,
    };

    let raw_min = style.min_size.maybe_resolve(parent_size, resolve_calc);
    let raw_max = style.max_size.maybe_resolve(parent_size, resolve_calc);
    let (eff_min, eff_max) = match (aspect_ratio, ratio_active) {
        (Some(ratio), true) => {
            // 传递约束不得压过对侧显式声明的 min/max 上下界（CSS Sizing 4 transferred constraints）。
            let t_min_w = raw_min.height.map(|h| (h * ratio).maybe_min(raw_max.width));
            let t_min_h = raw_min.width.map(|w| (w / ratio).maybe_min(raw_max.height));
            let t_max_w = raw_max.height.map(|h| (h * ratio).maybe_max(raw_min.width));
            let t_max_h = raw_max.width.map(|w| (w / ratio).maybe_max(raw_min.height));
            (
                Size {
                    width: max_opt(raw_min.width, t_min_w),
                    height: max_opt(raw_min.height, t_min_h),
                }
                .maybe_add(box_adj),
                Size {
                    width: min_opt(raw_max.width, t_max_w),
                    height: min_opt(raw_max.height, t_max_h),
                }
                .maybe_add(box_adj),
            )
        }
        _ => (raw_min.maybe_add(box_adj), raw_max.maybe_add(box_adj)),
    };

    let clamped = with_ratio.maybe_clamp(eff_min, eff_max);
    inputs.known_dimensions = inputs.known_dimensions.or(clamped);
    inputs
}

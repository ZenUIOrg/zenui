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
    AlignContentKeyword, BlockContainerStyle, BoxGenerationMode, Contain, ContainingBlockClaims,
    CoreStyle, Direction as TaffyDirection, FlexboxContainerStyle, Overflow, TextAlign,
};
#[cfg(feature = "css-grid")]
use taffy::style::{GridAutoFlow, GridContainerStyle};
use taffy::util::{MaybeMath, MaybeResolve, ResolveOrZero};
use taffy::{LayoutInput, LayoutOutput, Line, SizingMode};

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

#[cfg(feature = "css-grid")]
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

/// 与 Taffy `block.rs` 一致的块容器边缘外边距贴合判定，供替换叶子 `height: stretch` 精确对齐 `resolve_stretch_height`。
pub(super) fn block_children_margins_adjoin_own_edges(
    style: &Style,
    inputs: LayoutInput,
    calcs: &CalcArena,
) -> Line<bool> {
    let resolve_calc = |val: *const (), basis: f32| calcs.resolve(val, basis);
    let padding = style
        .padding
        .resolve_or_zero(inputs.parent_size.width, resolve_calc);
    let border = style
        .border
        .resolve_or_zero(inputs.parent_size.width, resolve_calc);
    let is_scroll =
        style.overflow.x.is_scroll_container() || style.overflow.y.is_scroll_container();
    let establishes_new_bfc = is_scroll
        || BlockContainerStyle::align_content(style).keyword != AlignContentKeyword::Normal
        || style.contain.establishes_independent_formatting_context();
    let can_collapse = !establishes_new_bfc && !style.position.is_out_of_flow();
    Line {
        start: inputs.vertical_margins_are_collapsible.start
            && can_collapse
            && padding.top == 0.0
            && border.top == 0.0,
        end: inputs.vertical_margins_are_collapsible.end
            && can_collapse
            && padding.bottom == 0.0
            && border.bottom == 0.0,
    }
}

/// 替换元素无文本叶子（如 `<image>`）的单源布局求值器。
///
/// Taffy 0.15.1 在块级布局中对 `item_is_compressible_replaced && !is_stretch` 传入
/// `known_dimensions = Size::NONE`，而 `compute_leaf_layout` 既不解析 `Dimension::stretch()`，
/// 也不将 `aspect-ratio` 传递到 `max_size`，且会对 `known_dimensions` 重施未受显式上界约束的
/// `style_min_size` 宽高比传递与无条件 `f32_max(height, width / ratio)`。直接在此单源求值可
/// 消除双重尺寸裁决，确保 `ComputeSize` 与 `PerformLayout` 严格一致，并遵循 CSS Sizing 4
/// 显式上下界优先于传递上下界的规则。
pub(super) fn compute_replaced_leaf_layout(
    inputs: LayoutInput,
    style: &Style,
    calcs: &CalcArena,
    margins_treated_as_zero: Line<bool>,
) -> LayoutOutput {
    let resolve_calc = |val: *const (), basis: f32| calcs.resolve(val, basis);
    let parent_size = inputs.parent_size;
    let padding = style
        .padding
        .resolve_or_zero(parent_size.width, resolve_calc);
    let border = style
        .border
        .resolve_or_zero(parent_size.width, resolve_calc);
    let padding_border = padding + border;
    let pb_sum = padding_border.sum_axes();
    let scrollbar_gutter = style.overflow.transpose().map(|overflow| match overflow {
        Overflow::Scroll => style.scrollbar_width,
        _ => 0.0,
    });
    let mut content_box_inset = padding_border;
    content_box_inset.right += scrollbar_gutter.x;
    content_box_inset.bottom += scrollbar_gutter.y;

    let (size, base_height, min_height) = if inputs.sizing_mode == SizingMode::ContentSize {
        let size = inputs
            .known_dimensions
            .unwrap_or(content_box_inset.sum_axes())
            .maybe_max(pb_sum.map(Some));
        (size, inputs.known_dimensions.height, None)
    } else {
        let box_adj = if style.box_sizing == BoxSizing::ContentBox {
            pb_sum
        } else {
            Size::ZERO
        };
        let aspect_ratio = style.aspect_ratio.filter(|&r| r.is_finite() && r > 0.0);

        // 仅当父布局算法未预填任何轴（如 block 布局传入 `Size::NONE`），或 Taffy `block.rs`
        // 在 `justify-self: stretch` 下因先求 `aspect-ratio` 覆盖了 `stretch` 关键字时，
        // 在此直接解析 `stretch` 关键字；避免覆盖 Flexbox 或 Grid/OOF 已裁决的结果。
        let stretch_from_parent =
            inputs.known_dimensions.width.is_none() && inputs.known_dimensions.height.is_none();
        let resolve_stretch_w = || -> Option<f32> {
            parent_size
                .width
                .is_some()
                .then(|| inputs.available_space.width.into_option())
                .flatten()
        };
        let resolve_stretch_h = || -> Option<f32> {
            let mut h = parent_size.height?;
            if !margins_treated_as_zero.start {
                h -= style
                    .margin
                    .top
                    .maybe_resolve(parent_size.width, resolve_calc)
                    .unwrap_or(0.0);
            }
            if !margins_treated_as_zero.end {
                h -= style
                    .margin
                    .bottom
                    .maybe_resolve(parent_size.width, resolve_calc)
                    .unwrap_or(0.0);
            }
            Some(h.max(0.0))
        };
        let stretch_w = (stretch_from_parent && style.size.width.is_stretch())
            .then(resolve_stretch_w)
            .flatten();
        let stretch_h = (stretch_from_parent && style.size.height.is_stretch())
            .then(resolve_stretch_h)
            .flatten();

        let resolved_raw = style.size.maybe_resolve(parent_size, resolve_calc);
        let style_definite = Size {
            width: resolved_raw.width.map(|w| w + box_adj.width),
            height: resolved_raw.height.map(|h| h + box_adj.height),
        };
        // 仅当某轴在样式上非显式定值时才采纳 `inputs.known_dimensions`；且若另一轴已定值并启用
        // `aspect-ratio`，非 `stretch` 的 `auto` 轴不得采纳 Taffy `block.rs` 预合成的宽高比值，
        // 而 `stretch` 轴在对侧轴已被 `block.rs` 填入时须重算真实 `stretch` 尺寸（而非采纳被
        // `aspect-ratio` 覆盖的 `known_dimensions`）。
        let base = match (style_definite.width, style_definite.height) {
            (Some(w), Some(h)) => Size {
                width: Some(w),
                height: Some(h),
            },
            (Some(w), None) => Size {
                width: Some(w),
                height: if style.size.height.is_stretch() {
                    if aspect_ratio.is_some() && inputs.known_dimensions.width.is_some() {
                        resolve_stretch_h()
                    } else {
                        inputs.known_dimensions.height.or(stretch_h)
                    }
                } else if aspect_ratio.is_some() {
                    None
                } else {
                    inputs.known_dimensions.height
                },
            },
            (None, Some(h)) => Size {
                width: if style.size.width.is_stretch() {
                    if aspect_ratio.is_some() && inputs.known_dimensions.height.is_some() {
                        resolve_stretch_w()
                    } else {
                        inputs.known_dimensions.width.or(stretch_w)
                    }
                } else if aspect_ratio.is_some() {
                    None
                } else {
                    inputs.known_dimensions.width
                },
                height: Some(h),
            },
            (None, None) => Size {
                width: inputs.known_dimensions.width.or(stretch_w),
                height: inputs.known_dimensions.height.or(stretch_h),
            },
        };

        // CSS Sizing 4：至少有一轴为自动尺寸时，`aspect-ratio` 参与推导自动轴并做跨轴 min/max 传递；
        // 两轴均已显式确定时，保持各自声明的 min/max 不做跨轴传递。
        let ratio_active =
            aspect_ratio.is_some() && !(base.width.is_some() && base.height.is_some());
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

        let size = with_ratio
            .unwrap_or(content_box_inset.sum_axes())
            .maybe_clamp(eff_min, eff_max)
            .maybe_max(pb_sum.map(Some));
        (size, with_ratio.height, eff_min.height)
    };

    let is_scroll_container =
        style.overflow.x.is_scroll_container() || style.overflow.y.is_scroll_container();
    let is_rtl = style.direction.is_rtl();
    let start_padding = if is_rtl { padding.right } else { padding.left };
    let end_padding = if is_rtl { padding.left } else { padding.right };
    let scrollable_overflow_rect = Rect {
        left: 0.0,
        right: start_padding
            + if is_scroll_container {
                end_padding
            } else {
                0.0
            },
        top: 0.0,
        bottom: padding.top
            + if is_scroll_container {
                padding.bottom
            } else {
                0.0
            },
    };
    let has_styles_preventing_collapse = !style.is_block()
        || is_scroll_container
        || style.position.is_out_of_flow()
        || style.contain.establishes_independent_formatting_context()
        || padding.top > 0.0
        || padding.bottom > 0.0
        || border.top > 0.0
        || border.bottom > 0.0
        || matches!(base_height, Some(h) if h > 0.0)
        || matches!(min_height, Some(h) if h > 0.0);
    let mut output = LayoutOutput::from_sizes(size, scrollable_overflow_rect);
    output.margins_can_collapse_through = !has_styles_preventing_collapse && size.height == 0.0;
    output
}

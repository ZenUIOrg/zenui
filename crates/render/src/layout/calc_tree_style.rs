//! 为 [`super::CalcTaffyView`] 封装带包含块裁决的 `taffy::Style` 只读视图。
//!
//! Taffy 的 Grid OOF 静态定位（`compute_grid_layout`）与 `compute_oof_layout` 统一以
//! [`CoreStyle::is_containing_block`] 作为唯一包含块政策入口；通过零拷贝包装覆盖该方法，
//! 使静态定位节点上的 `transform` / `filter` / `backdrop-filter` / `contain: layout | paint`
//! 与 `will-change` 包含块语义对网格区域静态定位与 OOF 认领完全可见且零分叉。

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

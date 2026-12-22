//! CSS 滚动扩展消费者：滚动边距/内边距、滚动吸附（Scroll Snap 1）、滚动条槽位（`scrollbar-gutter`）、
//! 逐轴过滚链阻断（`overscroll-behavior`）与确定性平滑滚动状态机（`scroll-behavior: smooth`）。
//!
//! 本模块与 [`super::scroll`] 单源共享容器几何与偏移契约，使场景、Windows 宿主与 `zenui-test`
//! 对同一份 CSS 声明产出完全一致的布局、裁剪、显露、吸附、过滚与平滑过渡行为。

use std::collections::HashMap;
use std::time::Duration;

use taffy::NodeId as TaffyNodeId;
use taffy::prelude::{BoxSizing as TaffyBoxSizing, Style as TaffyStyle};
use zenui_presentation::NodeId;
use zenui_style::cascade::{
    BoxEdges, FixedPx, LengthPercentageOrAuto, OverscrollVal, ResolveOutput, ScrollBehaviorVal,
    ScrollSnapAlignAxis, ScrollSnapAlignVal, ScrollSnapStopVal, ScrollSnapStrictness,
    ScrollSnapTypeVal, ScrollbarGutterVal, StandardProperty,
};
use zenui_style::{Direction, Overflow};

use crate::layout::calc_tree::CalcArena;
use crate::layout::geometry::{Point, Rect};

use super::Scene;
use super::cascade_bridge::should_apply;
use super::motion::PaintMatrix;
use super::paint_visuals::PaintVisuals;
use super::retained::RetainedLayout;
use super::scroll::{DEFAULT_SCROLLBAR_WIDTH, ScrollAxis, ScrollContainer, ScrollOffset};
use super::stacking::SceneLayer;
use super::style::{LegacyWinners, ResolvedStyle};

/// `scroll-snap-type: proximity` 的确定性吸附距离阈值上限（逻辑像素）。
const PROXIMITY_THRESHOLD_MAX_PX: f32 = 120.0;
/// `scroll-snap-type: proximity` 相对滚动口尺寸的比例系数。
const PROXIMITY_THRESHOLD_RATIO: f32 = 0.30;
/// 平滑滚动的最短与最长持续时间（毫秒）。
const SMOOTH_SCROLL_MIN_MS: u64 = 150;
const SMOOTH_SCROLL_MAX_MS: u64 = 350;
/// 平滑滚动的帧间隔（与 `MOTION_FRAME_INTERVAL` 对齐）。
const SMOOTH_SCROLL_FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// 单个元素的全部 CSS 滚动扩展计算值（稀疏挂载在 [`PaintVisuals`] 上，常态零内存占用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScrollStyle {
    pub(crate) scroll_margin: BoxEdges<FixedPx>,
    pub(crate) scroll_padding: BoxEdges<LengthPercentageOrAuto>,
    pub(crate) scroll_snap_type: ScrollSnapTypeVal,
    pub(crate) scroll_snap_align: ScrollSnapAlignVal,
    pub(crate) scroll_snap_stop: ScrollSnapStopVal,
    pub(crate) scrollbar_gutter: ScrollbarGutterVal,
    pub(crate) scrollbar_color: Option<([u8; 4], [u8; 4])>,
    pub(crate) overscroll_x: OverscrollVal,
    pub(crate) overscroll_y: OverscrollVal,
    pub(crate) scroll_behavior: ScrollBehaviorVal,
}

impl Default for ScrollStyle {
    fn default() -> Self {
        Self {
            scroll_margin: BoxEdges::all(FixedPx::ZERO),
            scroll_padding: BoxEdges::all(LengthPercentageOrAuto::Auto),
            scroll_snap_type: ScrollSnapTypeVal::NONE,
            scroll_snap_align: ScrollSnapAlignVal::NONE,
            scroll_snap_stop: ScrollSnapStopVal::Normal,
            scrollbar_gutter: ScrollbarGutterVal::Auto,
            scrollbar_color: None,
            overscroll_x: OverscrollVal::Auto,
            overscroll_y: OverscrollVal::Auto,
            scroll_behavior: ScrollBehaviorVal::Auto,
        }
    }
}

impl ScrollStyle {
    /// 编译期常量默认滚动扩展样式。
    pub(crate) const DEFAULT: Self = Self {
        scroll_margin: BoxEdges {
            top: FixedPx::ZERO,
            right: FixedPx::ZERO,
            bottom: FixedPx::ZERO,
            left: FixedPx::ZERO,
        },
        scroll_padding: BoxEdges {
            top: LengthPercentageOrAuto::Auto,
            right: LengthPercentageOrAuto::Auto,
            bottom: LengthPercentageOrAuto::Auto,
            left: LengthPercentageOrAuto::Auto,
        },
        scroll_snap_type: ScrollSnapTypeVal::NONE,
        scroll_snap_align: ScrollSnapAlignVal::NONE,
        scroll_snap_stop: ScrollSnapStopVal::Normal,
        scrollbar_gutter: ScrollbarGutterVal::Auto,
        scrollbar_color: None,
        overscroll_x: OverscrollVal::Auto,
        overscroll_y: OverscrollVal::Auto,
        scroll_behavior: ScrollBehaviorVal::Auto,
    };

    /// 全部滚动扩展字段均处于 CSS 初始值时返回 `true`。
    pub(crate) fn is_default(self) -> bool {
        self == Self::default()
    }

    /// 从级联输出提取滚动扩展字段并与已有值叠加（支持过渡/关键帧局部覆写）。
    pub(crate) fn overlay_from_cascade(
        out: &ResolveOutput,
        legacy_winners: LegacyWinners,
        base: Option<Self>,
    ) -> Option<Self> {
        use StandardProperty as P;
        let mut s = base.unwrap_or_default();
        let p = &out.style.props;
        let l = &out.style.layout;
        if should_apply(out, P::ScrollMarginTop, legacy_winners, &[]) {
            s.scroll_margin.top = p.scroll_margin.top;
        }
        if should_apply(out, P::ScrollMarginRight, legacy_winners, &[]) {
            s.scroll_margin.right = p.scroll_margin.right;
        }
        if should_apply(out, P::ScrollMarginBottom, legacy_winners, &[]) {
            s.scroll_margin.bottom = p.scroll_margin.bottom;
        }
        if should_apply(out, P::ScrollMarginLeft, legacy_winners, &[]) {
            s.scroll_margin.left = p.scroll_margin.left;
        }
        if should_apply(out, P::ScrollPaddingTop, legacy_winners, &[]) {
            s.scroll_padding.top = p.scroll_padding.top;
        }
        if should_apply(out, P::ScrollPaddingRight, legacy_winners, &[]) {
            s.scroll_padding.right = p.scroll_padding.right;
        }
        if should_apply(out, P::ScrollPaddingBottom, legacy_winners, &[]) {
            s.scroll_padding.bottom = p.scroll_padding.bottom;
        }
        if should_apply(out, P::ScrollPaddingLeft, legacy_winners, &[]) {
            s.scroll_padding.left = p.scroll_padding.left;
        }
        if should_apply(out, P::ScrollSnapType, legacy_winners, &[]) {
            s.scroll_snap_type = p.scroll_snap_type;
        }
        if should_apply(out, P::ScrollSnapAlign, legacy_winners, &[]) {
            s.scroll_snap_align = p.scroll_snap_align;
        }
        if should_apply(out, P::ScrollSnapStop, legacy_winners, &[]) {
            s.scroll_snap_stop = p.scroll_snap_stop;
        }
        if should_apply(out, P::ScrollbarGutter, legacy_winners, &[]) {
            s.scrollbar_gutter = p.scrollbar_gutter;
        }
        if should_apply(out, P::ScrollbarColor, legacy_winners, &[]) {
            s.scrollbar_color = p.scrollbar_color.map(|(t, k)| (t.0, k.0));
        }
        if should_apply(out, P::OverscrollBehaviorX, legacy_winners, &[]) {
            s.overscroll_x = l.overscroll_x;
        }
        if should_apply(out, P::OverscrollBehaviorY, legacy_winners, &[]) {
            s.overscroll_y = l.overscroll_y;
        }
        if should_apply(out, P::ScrollBehavior, legacy_winners, &[]) {
            s.scroll_behavior = p.scroll_behavior;
        }
        (!s.is_default()).then_some(s)
    }
}

/// 读取节点可选 [`PaintVisuals`] 中的 [`ScrollStyle`]，缺失时返回默认值。
pub(crate) fn scroll_style_of(visuals: Option<&PaintVisuals>) -> ScrollStyle {
    visuals
        .and_then(|v| v.scroll.as_deref().copied())
        .unwrap_or_default()
}

/// 计算 `scrollbar-gutter` 在行内起止两侧预留的逻辑像素槽宽 `(left, right)`。
///
/// 仅在块轴为滚动容器（`overflow-y` 为 `auto | scroll | hidden`，排除 `visible`/`clip`）
/// 且滚动条厚度为正（排除 `scrollbar-width: none`）时生效；`stable` 预留行内末端（LTR 右侧、
/// RTL 左侧），`stable both-edges` 在左右两端对称预留，宽度等于 `scrollbar_width + 2 * INSET`
/// 以确保滚动条完整落在预留槽内且不遮挡子内容。
pub(crate) fn scrollbar_gutter_insets(
    resolved: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
) -> (f32, f32) {
    let gutter = scroll_style_of(visuals).scrollbar_gutter;
    if gutter == ScrollbarGutterVal::Auto {
        return (0.0, 0.0);
    }
    if !matches!(
        resolved.effective_overflow_y(),
        Overflow::Auto | Overflow::Scroll | Overflow::Hidden
    ) {
        return (0.0, 0.0);
    }
    let sw = resolved
        .scrollbar_width()
        .unwrap_or(DEFAULT_SCROLLBAR_WIDTH);
    if !sw.is_finite() || sw <= 0.0 {
        return (0.0, 0.0);
    }
    let g = sw + crate::paint::SCROLLBAR_INSET * 2.0;
    match gutter {
        ScrollbarGutterVal::Auto => (0.0, 0.0),
        ScrollbarGutterVal::Stable => {
            if resolved.direction().is_rtl() {
                (g, 0.0)
            } else {
                (0.0, g)
            }
        }
        ScrollbarGutterVal::StableBothEdges => (g, g),
    }
}

/// 应用 `scrollbar-gutter` 之前的原始盒内边距与宽度快照，供 `motion_pass` 还原后单次重算。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PreGutterBox {
    pub(crate) pad_l: taffy::prelude::LengthPercentage,
    pub(crate) pad_r: taffy::prelude::LengthPercentage,
    pub(crate) width: taffy::prelude::Dimension,
    pub(crate) min_width: taffy::prelude::LengthPercentageAuto,
    pub(crate) max_width: taffy::prelude::LengthPercentageAuto,
}

impl PreGutterBox {
    /// 将叠加 `scrollbar-gutter` 前的原始内边距与宽度字段写回 `style`，避免动效叠加时重复累加或残留槽宽。
    pub(crate) fn restore(self, style: &mut TaffyStyle) {
        style.padding.left = self.pad_l;
        style.padding.right = self.pad_r;
        style.size.width = self.width;
        style.min_size.width = self.min_width;
        style.max_size.width = self.max_width;
    }
}

/// 将 `scrollbar-gutter` 预留槽宽单源同步到 Taffy 布局样式：
/// 将 `(left, right)` 槽宽并入内边距以收缩内部内容区域，并在 `box-sizing: content-box`
/// 下从显式确定的 `size.width` / `min_size.width` / `max_size.width` 扣除总槽宽以保持外边框盒总宽不变。
/// 若本次产生了非零槽宽调整，返回调整前的 [`PreGutterBox`] 以便动效阶段无重复累加地重建。
pub(crate) fn apply_scrollbar_gutter_to_taffy(
    style: &mut TaffyStyle,
    resolved: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    calcs: &mut CalcArena,
) -> Option<PreGutterBox> {
    let (gl, gr) = scrollbar_gutter_insets(resolved, visuals);
    if gl <= 0.0 && gr <= 0.0 {
        return None;
    }
    let snapshot = PreGutterBox {
        pad_l: style.padding.left,
        pad_r: style.padding.right,
        width: style.size.width,
        min_width: style.min_size.width,
        max_width: style.max_size.width,
    };
    if gl > 0.0 {
        style.padding.left = calcs.offset_length_percentage(style.padding.left, gl, true);
    }
    if gr > 0.0 {
        style.padding.right = calcs.offset_length_percentage(style.padding.right, gr, true);
    }
    if style.box_sizing == TaffyBoxSizing::ContentBox {
        let delta = -(gl + gr);
        style.size.width = calcs.offset_definite_dimension(style.size.width, delta, true);
        style.min_size.width = calcs.offset_definite_lpa(style.min_size.width, delta, true);
        style.max_size.width = calcs.offset_definite_lpa(style.max_size.width, delta, true);
    }
    Some(snapshot)
}

/// 按容器 `scroll-padding` 将滚动口矩形向内收缩为最优可视区（snapport）。
///
/// 百分比相对滚动口对应轴尺寸解析，`auto` 解析为 `0`；若对边之和超过滚动口尺寸，
/// 按比例缩减以维持非负宽高且不反转。
pub(crate) fn resolve_scroll_padding_box(
    scrollport: Rect,
    sp: BoxEdges<LengthPercentageOrAuto>,
) -> Rect {
    let resolve_axis = |v: LengthPercentageOrAuto, basis: f32| -> f32 {
        match v {
            LengthPercentageOrAuto::Auto => 0.0,
            LengthPercentageOrAuto::Value(lp) => lp.resolve_px(basis).max(0.0),
        }
    };
    let mut left = resolve_axis(sp.left, scrollport.width);
    let mut right = resolve_axis(sp.right, scrollport.width);
    let mut top = resolve_axis(sp.top, scrollport.height);
    let mut bottom = resolve_axis(sp.bottom, scrollport.height);
    if left + right > scrollport.width && (left + right) > 0.0 {
        let scale = scrollport.width / (left + right);
        left *= scale;
        right *= scale;
    }
    if top + bottom > scrollport.height && (top + bottom) > 0.0 {
        let scale = scrollport.height / (top + bottom);
        top *= scale;
        bottom *= scale;
    }
    Rect::new(
        scrollport.x + left,
        scrollport.y + top,
        (scrollport.width - left - right).max(0.0),
        (scrollport.height - top - bottom).max(0.0),
    )
}

/// 按元素 `scroll-margin` 将边框盒向外扩张（负值向内收缩）为滚动吸附/显露区域。
pub(crate) fn expand_rect_by_scroll_margin(rect: Rect, sm: BoxEdges<FixedPx>) -> Rect {
    let l = sm.left.to_f32_px();
    let r = sm.right.to_f32_px();
    let t = sm.top.to_f32_px();
    let b = sm.bottom.to_f32_px();
    if l == 0.0 && r == 0.0 && t == 0.0 && b == 0.0 {
        return rect;
    }
    let x0 = rect.x - l;
    let x1 = rect.right() + r;
    let y0 = rect.y - t;
    let y1 = rect.bottom() + b;
    let (x, w) = if x1 >= x0 {
        (x0, x1 - x0)
    } else {
        ((x0 + x1) * 0.5, 0.0)
    };
    let (y, h) = if y1 >= y0 {
        (y0, y1 - y0)
    } else {
        ((y0 + y1) * 0.5, 0.0)
    };
    Rect::new(x, y, w, h)
}

/// 单个滚动吸附容器内的已收集吸附目标（位于容器未滚动内容坐标系，已叠加 `scroll-margin`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollSnapTarget {
    node: NodeId,
    snap_area: Rect,
    align: ScrollSnapAlignVal,
    stop: ScrollSnapStopVal,
}

impl ScrollSnapTarget {
    /// 目标元素节点身份。
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// 叠加 `scroll-margin` 后在所属滚动容器未滚动内容坐标系下的吸附区域。
    pub const fn snap_area(self) -> Rect {
        self.snap_area
    }

    /// 目标元素的 `scroll-snap-align` 计算值。
    pub const fn align(self) -> ScrollSnapAlignVal {
        self.align
    }

    /// 目标元素的 `scroll-snap-stop` 计算值。
    pub const fn stop(self) -> ScrollSnapStopVal {
        self.stop
    }
}

/// 从整棵场景布局提取窗口根（`None`）继承自顶层非滚动根元素的滚动扩展样式。
///
/// 若 `layout.root` 的唯一非浮层顶层子元素自身不是可滚动容器，则将其 `scroll-padding`、
/// `scroll-snap-type`、`scroll-behavior`、`overscroll-behavior` 与 `scrollbar-color` 传播至
/// 窗口根（对齐浏览器根元素向视口传播契约）。
pub(crate) fn root_propagated_scroll_style(layout: &RetainedLayout) -> ScrollStyle {
    let Ok(children) = layout.tree.children(layout.root) else {
        return ScrollStyle::default();
    };
    let mut candidate: Option<TaffyNodeId> = None;
    for child in children {
        if layout.is_node_display_none(child) {
            continue;
        }
        let Some(meta) = layout.meta.get(&child) else {
            continue;
        };
        if meta.intrinsic == Some(super::style::Intrinsic::Overlay) {
            continue;
        }
        if candidate.is_some() {
            return ScrollStyle::default();
        }
        candidate = Some(child);
    }
    let Some(root_el) = candidate else {
        return ScrollStyle::default();
    };
    let Some(meta) = layout.meta.get(&root_el) else {
        return ScrollStyle::default();
    };
    if let Some(resolved) = meta.resolved
        && (resolved.effective_overflow_x().is_scrollable()
            || resolved.effective_overflow_y().is_scrollable())
    {
        return ScrollStyle::default();
    }
    let raw = scroll_style_of(meta.paint_visuals.as_deref());
    // 仅传播视口根级滚动属性；元素级 `scroll-margin`、`scroll-snap-{align,stop}` 与 `scrollbar-gutter` 保持默认。
    ScrollStyle {
        scroll_padding: raw.scroll_padding,
        scroll_snap_type: raw.scroll_snap_type,
        scrollbar_color: raw.scrollbar_color,
        overscroll_x: raw.overscroll_x,
        overscroll_y: raw.overscroll_y,
        scroll_behavior: raw.scroll_behavior,
        ..ScrollStyle::default()
    }
}

/// 为整棵已布局场景中所有启用 `scroll-snap-type` 的滚动容器收集直接归属其下的吸附目标。
pub(crate) fn collect_snap_targets(
    scene: &Scene,
) -> HashMap<Option<NodeId>, Vec<ScrollSnapTarget>> {
    let any_snap = scene
        .scroll_containers()
        .iter()
        .any(|c| c.scroll_snap_type().is_active());
    if !any_snap {
        return HashMap::new();
    }
    let mut map: HashMap<Option<NodeId>, Vec<ScrollSnapTarget>> = HashMap::new();
    for el in scene.elements() {
        let ss = el.scroll_style();
        if !ss.scroll_snap_align.is_active() {
            continue;
        }
        // 查找最近祖先滚动容器（遵守 overlay 层边界：浮层内元素不吸附到页面根容器）。
        let overlay = el.layer() == SceneLayer::Overlay;
        let mut blocked = false;
        let mut found_container: Option<(Option<NodeId>, PaintMatrix, ScrollContainer)> = None;
        let mut cur = el.parent();
        while let Some(pid) = cur {
            let Some(parent_el) = scene.node(pid) else {
                break;
            };
            if overlay && parent_el.layer() != SceneLayer::Overlay {
                blocked = true;
                break;
            }
            if let Some(&sc) = scene.scroll_container(Some(pid)) {
                found_container = Some((Some(pid), parent_el.world_transform_matrix(), sc));
                break;
            }
            // `overflow: hidden` 也是 CSS 滚动容器边界，阻断内部吸附点归属外层容器。
            let pr = parent_el.resolved_style();
            if pr.effective_overflow_x() == Overflow::Hidden
                || pr.effective_overflow_y() == Overflow::Hidden
            {
                blocked = true;
                break;
            }
            cur = parent_el.parent();
        }
        if found_container.is_none()
            && !blocked
            && !overlay
            && let Some(&root_sc) = scene.scroll_container(None)
        {
            found_container = Some((None, PaintMatrix::IDENTITY, root_sc));
        }
        let Some((c_key, c_world, sc)) = found_container else {
            continue;
        };
        if !sc.scroll_snap_type().is_active() {
            continue;
        }
        let expanded_local = expand_rect_by_scroll_margin(el.local_rect(), ss.scroll_margin);
        let area = if c_key.is_some() {
            let Some(inv) = c_world.inverse() else {
                continue;
            };
            let rel = inv.then(el.world_transform_matrix());
            let local_in_container = rel.map_rect(expanded_local);
            let pad = sc.padding_box();
            let border = sc.border_box();
            let local_pad_x = pad.x - border.x;
            let local_pad_y = pad.y - border.y;
            Rect::new(
                local_in_container.x - local_pad_x + sc.offset().x() as f32,
                local_in_container.y - local_pad_y + sc.offset().y() as f32,
                local_in_container.width,
                local_in_container.height,
            )
        } else {
            let scene_rect = el.world_transform_matrix().map_rect(expanded_local);
            Rect::new(
                scene_rect.x,
                scene_rect.y + sc.offset().y() as f32,
                scene_rect.width,
                scene_rect.height,
            )
        };
        map.entry(c_key).or_default().push(ScrollSnapTarget {
            node: el.id(),
            snap_area: area,
            align: ss.scroll_snap_align,
            stop: ss.scroll_snap_stop,
        });
    }
    map
}

/// 计算单轴上的单个候选吸附偏移。
fn axis_snap_position(
    area_start: f32,
    area_end: f32,
    port_start: f32,
    port_end: f32,
    align: ScrollSnapAlignAxis,
    rtl_inline: bool,
    max: i32,
) -> Option<i32> {
    let effective = if rtl_inline {
        match align {
            ScrollSnapAlignAxis::Start => ScrollSnapAlignAxis::End,
            ScrollSnapAlignAxis::End => ScrollSnapAlignAxis::Start,
            other => other,
        }
    } else {
        align
    };
    let raw = match effective {
        ScrollSnapAlignAxis::None => return None,
        ScrollSnapAlignAxis::Start => area_start - port_start,
        ScrollSnapAlignAxis::End => area_end - port_end,
        ScrollSnapAlignAxis::Center => {
            (area_start + area_end) * 0.5 - (port_start + port_end) * 0.5
        }
    };
    if !raw.is_finite() {
        return None;
    }
    Some((raw.round() as i32).clamp(0, max))
}

/// 滚动吸附求解的交互类型（CSS Scroll Snap 1 方向性滚动与显式终点跳转）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapScrollKind {
    /// 显式终点跳转（`scrollTo`、拖动滚动条松手、`Home`/`End`、显露或百分比跳转）：
    /// 面向目标点就近吸附，不触发方向性过滤或 `scroll-snap-stop: always` 拦截。
    Endpoint,
    /// 带预期方向的增量滚动（滚轮、`PageUp`/`PageDown`、轨道翻页、`scrollBy` 或步进命令）：
    /// 遵守 `scroll-snap-stop: always` 停靠点拦截，并在 `mandatory` 下优先沿滚动方向前进至下一吸附点。
    Directional,
}

/// 按 CSS Scroll Snap 1 求解从 `current` 滚向 `intended` 后的最终吸附落点。
pub(crate) fn solve_snap_offset(
    container: &ScrollContainer,
    targets: &[ScrollSnapTarget],
    direction: Direction,
    current: ScrollOffset,
    intended: ScrollOffset,
    kind: SnapScrollKind,
) -> ScrollOffset {
    let clamped = container.clamp(intended);
    let snap_type = container.scroll_snap_type();
    if !snap_type.is_active() || targets.is_empty() {
        return clamped;
    }
    let pad = container.padding_box();
    let local_scrollport = Rect::new(0.0, 0.0, pad.width, pad.height);
    let snapport = resolve_scroll_padding_box(local_scrollport, container.scroll_padding());
    let snap_x = snap_type.snaps_x() && container.accepts_horizontal();
    let snap_y = snap_type.snaps_y() && container.accepts_vertical();
    let rtl = direction.is_rtl();
    let max = container.max_offset();
    let directional = kind == SnapScrollKind::Directional;

    let mut x_cands: Vec<(i32, bool)> = Vec::new();
    let mut y_cands: Vec<(i32, bool)> = Vec::new();
    let mut xy_pairs: Vec<(i32, i32, bool)> = Vec::new();
    for t in targets {
        let always = t.stop == ScrollSnapStopVal::Always;
        let cx = snap_x
            .then(|| {
                axis_snap_position(
                    t.snap_area.x,
                    t.snap_area.right(),
                    snapport.x,
                    snapport.right(),
                    t.align.inline,
                    rtl,
                    max.x(),
                )
            })
            .flatten();
        let cy = snap_y
            .then(|| {
                axis_snap_position(
                    t.snap_area.y,
                    t.snap_area.bottom(),
                    snapport.y,
                    snapport.bottom(),
                    t.align.block,
                    false,
                    max.y(),
                )
            })
            .flatten();
        if let Some(x) = cx {
            x_cands.push((x, always));
        }
        if let Some(y) = cy {
            y_cands.push((y, always));
        }
        if let (Some(x), Some(y)) = (cx, cy) {
            xy_pairs.push((x, y, always));
        }
    }

    let solve_axis = |cands: &[(i32, bool)], cur: i32, dest: i32, port_extent: f32| -> i32 {
        if cands.is_empty() {
            return dest;
        }
        if directional {
            // `scroll-snap-stop: always`：方向性滚动不得越过移动方向上的首个 `always` 停靠点。
            if dest > cur {
                if let Some(stop_pos) = cands
                    .iter()
                    .filter(|&&(pos, always)| always && pos > cur && pos <= dest)
                    .map(|&(pos, _)| pos)
                    .min()
                {
                    return stop_pos;
                }
            } else if dest < cur
                && let Some(stop_pos) = cands
                    .iter()
                    .filter(|&&(pos, always)| always && pos < cur && pos >= dest)
                    .map(|&(pos, _)| pos)
                    .max()
            {
                return stop_pos;
            }
        }
        // 方向性滚动优先选择严格位于滚动前方的候选点，防止单步滚轮在宽卡片 `mandatory` 下被吸回原点。
        let dir_best = if directional && dest != cur {
            cands
                .iter()
                .copied()
                .filter(|&(pos, _)| if dest > cur { pos > cur } else { pos < cur })
                .min_by_key(|&(pos, _)| ((i64::from(pos) - i64::from(dest)).abs(), pos))
                .map(|(pos, _)| pos)
        } else {
            None
        };
        let all_best = cands
            .iter()
            .copied()
            .min_by_key(|&(pos, _)| ((i64::from(pos) - i64::from(dest)).abs(), pos))
            .map_or(dest, |(pos, _)| pos);
        match snap_type.strictness {
            ScrollSnapStrictness::Mandatory => dir_best.unwrap_or(all_best),
            ScrollSnapStrictness::Proximity => {
                let candidate = if directional && dest != cur {
                    let Some(pos) = dir_best else {
                        return dest;
                    };
                    pos
                } else {
                    all_best
                };
                let thresh = (port_extent * PROXIMITY_THRESHOLD_RATIO)
                    .clamp(1.0, PROXIMITY_THRESHOLD_MAX_PX);
                if ((i64::from(candidate) - i64::from(dest)).abs() as f32) <= thresh {
                    candidate
                } else {
                    dest
                }
            }
        }
    };

    // 双轴 `both` 且全部候选成 2D 对时优先按欧氏距离联合选点。
    if snap_x
        && snap_y
        && !xy_pairs.is_empty()
        && xy_pairs.len() == x_cands.len().max(y_cands.len())
    {
        let dx_move = i64::from(clamped.x()) - i64::from(current.x());
        let dy_move = i64::from(clamped.y()) - i64::from(current.y());
        if directional && (dx_move != 0 || dy_move != 0) {
            let always_hit = xy_pairs
                .iter()
                .filter(|&&(px, py, always)| {
                    if !always {
                        return false;
                    }
                    // 静止轴不施加等于约束，避免拦截点因另一轴对齐坐标不同而被跳过。
                    let x_between = (dx_move > 0 && px > current.x() && px <= clamped.x())
                        || (dx_move < 0 && px < current.x() && px >= clamped.x())
                        || dx_move == 0;
                    let y_between = (dy_move > 0 && py > current.y() && py <= clamped.y())
                        || (dy_move < 0 && py < current.y() && py >= clamped.y())
                        || dy_move == 0;
                    x_between && y_between
                })
                .min_by_key(|&&(px, py, _)| {
                    let dx = i128::from(px) - i128::from(current.x());
                    let dy = i128::from(py) - i128::from(current.y());
                    (dx * dx + dy * dy, px, py)
                });
            if let Some(&(px, py, _)) = always_hit {
                return ScrollOffset::new(px, py);
            }
        }
        let dir_best = if directional && (dx_move != 0 || dy_move != 0) {
            let both_dir = xy_pairs
                .iter()
                .copied()
                .filter(|&(px, py, _)| {
                    let x_ok = match dx_move.cmp(&0) {
                        std::cmp::Ordering::Greater => px > current.x(),
                        std::cmp::Ordering::Less => px < current.x(),
                        std::cmp::Ordering::Equal => true,
                    };
                    let y_ok = match dy_move.cmp(&0) {
                        std::cmp::Ordering::Greater => py > current.y(),
                        std::cmp::Ordering::Less => py < current.y(),
                        std::cmp::Ordering::Equal => true,
                    };
                    x_ok && y_ok
                })
                .min_by_key(|&(px, py, _)| {
                    let dx = i128::from(px) - i128::from(clamped.x());
                    let dy = i128::from(py) - i128::from(clamped.y());
                    (dx * dx + dy * dy, px, py)
                });
            // 斜向滚屏若稀疏网格上无双轴同时前进的候选，回退至主移动轴严格前进的候选点。
            both_dir.or_else(|| {
                (dx_move != 0 && dy_move != 0)
                    .then(|| {
                        let x_dominant = dx_move.abs() >= dy_move.abs();
                        xy_pairs
                            .iter()
                            .copied()
                            .filter(|&(px, py, _)| {
                                if x_dominant {
                                    (dx_move > 0 && px > current.x())
                                        || (dx_move < 0 && px < current.x())
                                } else {
                                    (dy_move > 0 && py > current.y())
                                        || (dy_move < 0 && py < current.y())
                                }
                            })
                            .min_by_key(|&(px, py, _)| {
                                let dx = i128::from(px) - i128::from(clamped.x());
                                let dy = i128::from(py) - i128::from(clamped.y());
                                (dx * dx + dy * dy, px, py)
                            })
                    })
                    .flatten()
            })
        } else {
            None
        };
        let all_best = xy_pairs
            .iter()
            .copied()
            .min_by_key(|&(px, py, _)| {
                let dx = i128::from(px) - i128::from(clamped.x());
                let dy = i128::from(py) - i128::from(clamped.y());
                (dx * dx + dy * dy, px, py)
            })
            .expect("non-empty xy_pairs");
        return match snap_type.strictness {
            ScrollSnapStrictness::Mandatory => {
                let chosen = dir_best.unwrap_or(all_best);
                ScrollOffset::new(chosen.0, chosen.1)
            }
            ScrollSnapStrictness::Proximity => {
                let chosen = if directional && (dx_move != 0 || dy_move != 0) {
                    let Some(pair) = dir_best else {
                        return clamped;
                    };
                    pair
                } else {
                    all_best
                };
                let tx = (snapport.width * PROXIMITY_THRESHOLD_RATIO)
                    .clamp(1.0, PROXIMITY_THRESHOLD_MAX_PX);
                let ty = (snapport.height * PROXIMITY_THRESHOLD_RATIO)
                    .clamp(1.0, PROXIMITY_THRESHOLD_MAX_PX);
                let nx = if ((i64::from(chosen.0) - i64::from(clamped.x())).abs() as f32) <= tx {
                    chosen.0
                } else {
                    clamped.x()
                };
                let ny = if ((i64::from(chosen.1) - i64::from(clamped.y())).abs() as f32) <= ty {
                    chosen.1
                } else {
                    clamped.y()
                };
                ScrollOffset::new(nx, ny)
            }
        };
    }

    let next_x = if snap_x {
        solve_axis(&x_cands, current.x(), clamped.x(), snapport.width)
    } else {
        clamped.x()
    };
    let next_y = if snap_y {
        solve_axis(&y_cands, current.y(), clamped.y(), snapport.height)
    } else {
        clamped.y()
    };
    ScrollOffset::new(next_x, next_y)
}

/// 在 `scroll_into_view` / 焦点显露期间与 `scroll-snap-type`（`mandatory` 与 `proximity`）协同对齐：
/// - 若被显露节点本身是容器的吸附目标，按其 `scroll-snap-align` 求解终点吸附（`both` 容器中单轴吸附目标同步补齐未覆盖轴）；
/// - 若为非吸附后代，先筛选吸附后仍与目标在最优可视区内相交的吸附目标，再按 `Endpoint` 求解
///   （`proximity` 无相交候选时直接保持原显露偏移避免将显露目标滚出视口；`mandatory` 退回全集以坚守 mandatory 不变量）。
pub(crate) fn snap_reveal_offset(
    container: &ScrollContainer,
    targets: &[ScrollSnapTarget],
    direction: Direction,
    revealed_node: NodeId,
    target_in_content: Rect,
    current: ScrollOffset,
    revealed: ScrollOffset,
) -> ScrollOffset {
    let snap_type = container.scroll_snap_type();
    if !snap_type.is_active() || targets.is_empty() {
        return revealed;
    }
    let pad = container.padding_box();
    let local_scrollport = Rect::new(0.0, 0.0, pad.width, pad.height);
    let snapport = resolve_scroll_padding_box(local_scrollport, container.scroll_padding());
    let snap_x = snap_type.snaps_x() && container.accepts_horizontal();
    let snap_y = snap_type.snaps_y() && container.accepts_vertical();
    let rtl = direction.is_rtl();
    let max = container.max_offset();

    let target_keeps_rect_visible = |t: ScrollSnapTarget| -> bool {
        let cx = snap_x
            .then(|| {
                axis_snap_position(
                    t.snap_area.x,
                    t.snap_area.right(),
                    snapport.x,
                    snapport.right(),
                    t.align.inline,
                    rtl,
                    max.x(),
                )
            })
            .flatten();
        let cy = snap_y
            .then(|| {
                axis_snap_position(
                    t.snap_area.y,
                    t.snap_area.bottom(),
                    snapport.y,
                    snapport.bottom(),
                    t.align.block,
                    false,
                    max.y(),
                )
            })
            .flatten();
        if cx.is_none() && cy.is_none() {
            return false;
        }
        let x_ok = cx.is_none_or(|px| {
            let ox = px as f32;
            target_in_content.right() > snapport.x + ox
                && target_in_content.x < snapport.right() + ox
        });
        let y_ok = cy.is_none_or(|py| {
            let oy = py as f32;
            target_in_content.bottom() > snapport.y + oy
                && target_in_content.y < snapport.bottom() + oy
        });
        x_ok && y_ok
    };

    if let Some(own) = targets.iter().find(|t| t.node == revealed_node) {
        let own_snapped = solve_snap_offset(
            container,
            std::slice::from_ref(own),
            direction,
            current,
            revealed,
            SnapScrollKind::Endpoint,
        );
        let covers_x = !snap_x || own.align.inline != ScrollSnapAlignAxis::None;
        let covers_y = !snap_y || own.align.block != ScrollSnapAlignAxis::None;
        if covers_x && covers_y {
            return own_snapped;
        }
        let uncovered_targets: Vec<ScrollSnapTarget> = targets
            .iter()
            .copied()
            .map(|mut t| {
                if covers_x {
                    t.align.inline = ScrollSnapAlignAxis::None;
                }
                if covers_y {
                    t.align.block = ScrollSnapAlignAxis::None;
                }
                t
            })
            .filter(|t| {
                t.align.inline != ScrollSnapAlignAxis::None
                    || t.align.block != ScrollSnapAlignAxis::None
            })
            .collect();
        if uncovered_targets.is_empty() {
            return own_snapped;
        }
        let visible_uncovered: Vec<ScrollSnapTarget> = uncovered_targets
            .iter()
            .copied()
            .filter(|&t| target_keeps_rect_visible(t))
            .collect();
        let pool = if visible_uncovered.is_empty() {
            if snap_type.strictness == ScrollSnapStrictness::Proximity {
                return own_snapped;
            }
            uncovered_targets.as_slice()
        } else {
            visible_uncovered.as_slice()
        };
        return solve_snap_offset(
            container,
            pool,
            direction,
            current,
            own_snapped,
            SnapScrollKind::Endpoint,
        );
    }

    let visible_targets: Vec<ScrollSnapTarget> = targets
        .iter()
        .copied()
        .filter(|&t| target_keeps_rect_visible(t))
        .collect();
    if visible_targets.is_empty() {
        if snap_type.strictness == ScrollSnapStrictness::Proximity {
            return revealed;
        }
        return solve_snap_offset(
            container,
            targets,
            direction,
            current,
            revealed,
            SnapScrollKind::Endpoint,
        );
    }
    if snap_type.strictness == ScrollSnapStrictness::Mandatory {
        let needs_x = snap_x
            && targets
                .iter()
                .any(|t| t.align.inline != ScrollSnapAlignAxis::None)
            && !visible_targets
                .iter()
                .any(|t| t.align.inline != ScrollSnapAlignAxis::None);
        let needs_y = snap_y
            && targets
                .iter()
                .any(|t| t.align.block != ScrollSnapAlignAxis::None)
            && !visible_targets
                .iter()
                .any(|t| t.align.block != ScrollSnapAlignAxis::None);
        if needs_x || needs_y {
            let mut augmented = visible_targets;
            if needs_x {
                augmented.extend(
                    targets
                        .iter()
                        .copied()
                        .filter(|t| t.align.inline != ScrollSnapAlignAxis::None)
                        .map(|mut t| {
                            t.align.block = ScrollSnapAlignAxis::None;
                            t
                        }),
                );
            }
            if needs_y {
                augmented.extend(
                    targets
                        .iter()
                        .copied()
                        .filter(|t| t.align.block != ScrollSnapAlignAxis::None)
                        .map(|mut t| {
                            t.align.inline = ScrollSnapAlignAxis::None;
                            t
                        }),
                );
            }
            return solve_snap_offset(
                container,
                &augmented,
                direction,
                current,
                revealed,
                SnapScrollKind::Endpoint,
            );
        }
    }
    solve_snap_offset(
        container,
        &visible_targets,
        direction,
        current,
        revealed,
        SnapScrollKind::Endpoint,
    )
}

/// 在 `boundary` 上界内将 `node` 逐层显露到可滚动祖先（支持 `scroll-margin`、`scroll-padding` 与 `mandatory` 吸附）。
pub(crate) fn scroll_offsets_to_reveal_within(
    scene: &Scene,
    node: NodeId,
    boundary: Option<NodeId>,
) -> Vec<(Option<NodeId>, ScrollOffset)> {
    let Some(element) = scene.node(node) else {
        return Vec::new();
    };
    let (raw_local_rect, mut target_world, is_edit) = scene.reveal_local_geometry(node, element);
    let target_local_rect = if is_edit {
        raw_local_rect
    } else {
        expand_rect_by_scroll_margin(raw_local_rect, element.scroll_style().scroll_margin)
    };
    let overlay = element.layer() == SceneLayer::Overlay;
    let mut changes = Vec::new();
    if is_edit && let Some(container) = scene.scroll_container(Some(node)) {
        let container_world = element.world_transform_matrix();
        let (next_offset, shifted_world) = super::scroll::reveal_in_element_container(
            container,
            container_world,
            target_local_rect,
            target_world,
            false,
        );
        if next_offset != container.offset() {
            changes.push((Some(node), next_offset));
            target_world = shifted_world;
        }
    }
    let mut current = element.parent();
    while let Some(id) = current {
        let Some(parent) = scene.node(id) else {
            break;
        };
        if boundary.is_none() && overlay && parent.layer() != SceneLayer::Overlay {
            break;
        }
        if let Some(container) = scene.scroll_container(Some(id)) {
            let container_world = if is_edit {
                parent.world_transform_matrix()
            } else {
                parent.target_world_transform_matrix()
            };
            let (revealed_offset, mut shifted_world) = super::scroll::reveal_in_element_container(
                container,
                container_world,
                target_local_rect,
                target_world,
                !is_edit,
            );
            let next_offset = if is_edit {
                revealed_offset
            } else {
                let target_in_content = container_world
                    .inverse()
                    .map(|inv| {
                        let local_rect = inv.then(target_world).map_rect(target_local_rect);
                        let pad = container.padding_box();
                        let border = container.border_box();
                        let lx = pad.x - border.x;
                        let ly = pad.y - border.y;
                        Rect::new(
                            local_rect.x - lx + container.offset().x() as f32,
                            local_rect.y - ly + container.offset().y() as f32,
                            local_rect.width,
                            local_rect.height,
                        )
                    })
                    .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                snap_reveal_offset(
                    container,
                    scene.scroll_snap_targets(Some(id)),
                    parent.resolved_style().direction(),
                    node,
                    target_in_content,
                    container.offset(),
                    revealed_offset,
                )
            };
            if next_offset != revealed_offset {
                let dx = -(next_offset.x() - revealed_offset.x()) as f32;
                let dy = -(next_offset.y() - revealed_offset.y()) as f32;
                let [a, b, c, d, _, _] = container_world.components();
                shifted_world =
                    PaintMatrix::translate(a * dx + c * dy, b * dx + d * dy).then(shifted_world);
            }
            if next_offset != container.offset() {
                changes.push((Some(id), next_offset));
                target_world = shifted_world;
            }
        }
        if boundary == Some(id) {
            return changes;
        }
        current = parent.parent();
    }
    if boundary.is_some() {
        return Vec::new();
    }
    if !overlay && let Some(container) = scene.scroll_container(None) {
        let scene_rect = target_world.map_rect(target_local_rect);
        let revealed = super::scroll::reveal_offset_against_box(
            container,
            container.padding_box(),
            scene_rect,
            !is_edit,
        );
        let next_offset = if is_edit {
            revealed
        } else {
            let target_in_content = Rect::new(
                scene_rect.x,
                scene_rect.y + container.offset().y() as f32,
                scene_rect.width,
                scene_rect.height,
            );
            snap_reveal_offset(
                container,
                scene.scroll_snap_targets(None),
                scene.direction(),
                node,
                target_in_content,
                container.offset(),
                revealed,
            )
        };
        if next_offset != container.offset() {
            changes.push((None, next_offset));
        }
    }
    changes
}

/// 沿指定滚动轴解析指针下的滚动链，严格遵守每容器的 `overscroll-behavior-{x,y}` 阻断边界。
///
/// 任一滚动容器（`overflow` 为 `auto | scroll | hidden`，排除 `visible`/`clip`）若在 `axis` 上声明
/// `contain` 或 `none`，即使当前已抵边界或该轴不可滚动，也立即终止向更外层容器或窗口根的滚轮传播。
pub(crate) fn scroll_chain_at_axis(
    scene: &Scene,
    point: Point,
    axis: ScrollAxis,
) -> Vec<Option<NodeId>> {
    let viewport = Rect::new(
        0.0,
        0.0,
        scene.viewport().width(),
        scene.viewport().height(),
    );
    if !viewport.contains(point) {
        return if axis == ScrollAxis::Vertical {
            vec![None]
        } else {
            Vec::new()
        };
    }
    let Some(target) = scene.hit_test(point) else {
        return if axis == ScrollAxis::Vertical {
            vec![None]
        } else {
            Vec::new()
        };
    };
    let Some(target_el) = scene.node(target) else {
        return Vec::new();
    };
    let overlay = target_el.layer() == SceneLayer::Overlay;
    let mut chain = Vec::new();
    let mut current = Some(target);
    let mut blocked_by_overscroll = false;
    while let Some(id) = current {
        let Some(element) = scene.node(id) else {
            break;
        };
        if overlay && element.layer() != SceneLayer::Overlay {
            break;
        }
        let resolved = element.resolved_style();
        let is_scroll_container = matches!(
            resolved.effective_overflow_x(),
            Overflow::Auto | Overflow::Scroll | Overflow::Hidden
        ) || matches!(
            resolved.effective_overflow_y(),
            Overflow::Auto | Overflow::Scroll | Overflow::Hidden
        );
        if let Some(container) = scene.scroll_container(Some(id))
            && container.axis_scrollable(axis)
        {
            chain.push(Some(id));
        }
        if is_scroll_container {
            let ss = element.scroll_style();
            let ob = match axis {
                ScrollAxis::Horizontal => ss.overscroll_x,
                ScrollAxis::Vertical => ss.overscroll_y,
            };
            if ob != OverscrollVal::Auto {
                blocked_by_overscroll = true;
                break;
            }
        }
        current = element.parent();
    }
    if !overlay && !blocked_by_overscroll && axis == ScrollAxis::Vertical {
        chain.push(None);
    }
    chain
}

#[derive(Clone, Copy, Debug)]
struct SmoothScrollEntry {
    from: ScrollOffset,
    to: ScrollOffset,
    elapsed: Duration,
    duration: Duration,
}

/// 确定性平滑滚动追踪器（供 `zenui-windows` 宿主与 `zenui-test` 共享单源缓动曲线）。
///
/// 由调用方注入相对时间增量 `advance(delta)` 驱动，不含系统时钟调用；
/// `reduced_motion == true` 时直接返回终态偏移且不进入动画状态。
#[derive(Clone, Debug, Default)]
pub struct SmoothScrollTracker {
    active: HashMap<Option<NodeId>, SmoothScrollEntry>,
}

impl SmoothScrollTracker {
    /// 创建空闲的平滑滚动追踪器。
    #[must_use]
    pub fn new() -> Self {
        Self {
            active: HashMap::new(),
        }
    }

    /// 启动或重定位单个滚动容器的平滑过渡。
    ///
    /// 若 `from == to` 或启用 `reduced_motion`，取消旧过渡并返回 `Some(to)`（调用方应立即落盘）；
    /// 否则登记过渡并返回 `None`（调用方应随后按 [`Self::frame_delay`] 推进 [`Self::advance`]）。
    pub fn start(
        &mut self,
        target: Option<NodeId>,
        from: ScrollOffset,
        to: ScrollOffset,
        reduced_motion: bool,
    ) -> Option<ScrollOffset> {
        if from == to || reduced_motion {
            self.active.remove(&target);
            return Some(to);
        }
        let dx = f64::from(to.x()) - f64::from(from.x());
        let dy = f64::from(to.y()) - f64::from(from.y());
        let dist = dx.hypot(dy);
        let ms = ((SMOOTH_SCROLL_MIN_MS as f64) + dist * 0.15)
            .clamp(SMOOTH_SCROLL_MIN_MS as f64, SMOOTH_SCROLL_MAX_MS as f64)
            .round() as u64;
        self.active.insert(
            target,
            SmoothScrollEntry {
                from,
                to,
                elapsed: Duration::ZERO,
                duration: Duration::from_millis(ms),
            },
        );
        None
    }

    /// 取消指定容器正在进行的平滑过渡（用于用户手动拖动滚动条或滚轮打断）。
    pub fn cancel(&mut self, target: Option<NodeId>) {
        self.active.remove(&target);
    }

    /// 清除全部容器的平滑过渡状态（用于窗口隐藏/关闭复位）。
    pub fn clear(&mut self) {
        self.active.clear();
    }

    /// 按当前场景存活滚动容器裁剪并夹取活跃目标偏移。
    ///
    /// `lookup` 返回存活容器的 `(当前偏移, 最大偏移)`；已卸载或目标被夹取后已与当前偏移重合的
    /// 条目立即清理；若内容收缩改变了终点或起点范围，则以 `current` 为新起点重锚剩余时长，
    /// 保证后续采样在 `[0, max]` 内严格单调无回跳。
    pub fn retain_containers(
        &mut self,
        mut lookup: impl FnMut(Option<NodeId>) -> Option<(ScrollOffset, ScrollOffset)>,
    ) {
        self.active.retain(|&target, entry| {
            let Some((current, max)) = lookup(target) else {
                return false;
            };
            let max_x = max.x().max(0);
            let max_y = max.y().max(0);
            let clamped_to =
                ScrollOffset::new(entry.to.x().clamp(0, max_x), entry.to.y().clamp(0, max_y));
            let clamped_from = ScrollOffset::new(
                entry.from.x().clamp(0, max_x),
                entry.from.y().clamp(0, max_y),
            );
            let clamped_cur =
                ScrollOffset::new(current.x().clamp(0, max_x), current.y().clamp(0, max_y));
            if clamped_to == clamped_cur {
                return false;
            }
            if clamped_to != entry.to || clamped_from != entry.from {
                let remaining = entry
                    .duration
                    .saturating_sub(entry.elapsed)
                    .max(Duration::from_millis(1));
                entry.from = clamped_cur;
                entry.to = clamped_to;
                entry.elapsed = Duration::ZERO;
                entry.duration = remaining;
            }
            true
        });
    }

    /// 当前是否仍有至少一个容器正在平滑滚动。
    #[must_use]
    pub fn is_animating(&self) -> bool {
        !self.active.is_empty()
    }

    /// 若存在活跃平滑滚动，返回建议的下一帧定时器延迟；空闲时返回 `None`。
    #[must_use]
    pub fn frame_delay(&self) -> Option<Duration> {
        self.is_animating().then_some(SMOOTH_SCROLL_FRAME_INTERVAL)
    }

    /// 查询指定容器当前平滑过渡的终态目标偏移（无活跃过渡时返回 `None`）。
    #[must_use]
    pub fn target_offset(&self, target: Option<NodeId>) -> Option<ScrollOffset> {
        self.active.get(&target).map(|entry| entry.to)
    }

    /// 推进所有活跃平滑过渡 `delta`，返回本帧采样后的 `(容器, 偏移)` 列表并清理已完结条目。
    pub fn advance(&mut self, delta: Duration) -> Vec<(Option<NodeId>, ScrollOffset)> {
        if self.active.is_empty() || delta.is_zero() {
            return Vec::new();
        }
        let mut updates = Vec::with_capacity(self.active.len());
        let mut finished = Vec::new();
        for (&target, entry) in &mut self.active {
            entry.elapsed = entry.elapsed.saturating_add(delta);
            let dur_s = entry.duration.as_secs_f64().max(1e-6);
            let p = (entry.elapsed.as_secs_f64() / dur_s).clamp(0.0, 1.0);
            if p >= 1.0 {
                updates.push((target, entry.to));
                finished.push(target);
            } else {
                // 三次缓出 `1 - (1 - p)^3`：初速柔和响应，末端自然减速贴合目标。
                let eased = 1.0 - (1.0 - p).powi(3);
                let dx = f64::from(entry.to.x()) - f64::from(entry.from.x());
                let dy = f64::from(entry.to.y()) - f64::from(entry.from.y());
                let x = (f64::from(entry.from.x()) + dx * eased)
                    .round()
                    .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
                let y = (f64::from(entry.from.y()) + dy * eased)
                    .round()
                    .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
                updates.push((target, ScrollOffset::new(x, y)));
            }
        }
        for target in finished {
            self.active.remove(&target);
        }
        updates
    }
}

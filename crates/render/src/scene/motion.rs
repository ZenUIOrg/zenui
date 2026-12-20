//! renderer 拥有的动画时钟、paint 过渡与 overlay 进出场。
//!
//! 时钟由宿主推进：`SceneCache::advance` 只改变时间，场景构建读取当前时间并
//! 产出中间帧。场景报告 `is_animating`/`frame_delay`，宿主据此决定是否请求
//! 下一帧；没有活动动画时两者都表示空闲，不安排帧。
//!
//! 只有声明了 `transition-*` 的元素产生中间帧；overlay 的进出场沿用 overlay
//! 根自己的过渡声明。没有声明、时长为零、系统减少动态或高对比度时直接使用
//! 最终值。中间帧只改变绘制属性（颜色、不透明度、圆角、阴影与绘制变换）：
//! 元素布局矩形保持稳定几何，命中、caret 与 UIA 跟随当前帧变换，焦点显露与锚点放置使用目标帧变换（ADR-0077 / ADR-0079）。
//!
//! overlay 退出时子树已经不在新快照里，场景把上一帧的绘制记录保留到退出
//! 完成再丢弃；这些记录只参与绘制与 damage，不进入元素列表，因此退出阶段
//! 不可命中，也不出现在辅助功能树中。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::NodeId;
use zenui_style::cascade::{TransitionEasing, TransitionPropertyMask};
use zenui_style::{Direction, LoopAnimation, PaintTransform};

use crate::layout::geometry::{Point, Rect};

use super::clip_path::{ResolvedClipPath, compute_world_paint_bounds};
use super::interaction::SceneEnv;
use super::motion_transform::{flatten_matching_cascade_blend, interpolate_transform_local};
use super::property_tree::{EffectGroupKey, union_non_empty};
use super::retained::RetainedLayout;
use super::style::{PaintTransition, ResolvedStyle, sample_cubic_bezier_f64};
use super::{
    ClipId, ClipShape, DisplayItem, DisplayItemKey, DisplayPayload, EffectId, EffectSpan,
    PaintChunk, Scene, TransformId,
};

pub(crate) use super::motion_transform::{CascadeTransform, PaintMatrix, SampledTransform};

/// 有活动动画时相邻两帧的最大间隔。
pub const MOTION_FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// 确定性渲染时钟。
///
/// 时钟从 0 开始，只由宿主调用 [`Ticker::advance`] 推进；场景构建读取
/// [`Ticker::now`] 计算中间帧。相同输入序列产生同一组时间与像素，测试不需要
/// 真实帧或平台计时器。宿主可用真实经过时间推进它，但时钟本身不读取系统时间。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ticker {
    now_ms: u64,
}

impl Ticker {
    /// 从 0 开始的时钟。
    pub const fn new() -> Self {
        Self { now_ms: 0 }
    }

    /// 当前时间；从时钟创建起累计。
    pub const fn now(self) -> Duration {
        Duration::from_millis(self.now_ms)
    }

    /// 当前时间（毫秒）。
    pub const fn now_millis(self) -> u64 {
        self.now_ms
    }

    /// 推进时钟；亚毫秒部分按整毫秒截断，负向时间不存在。
    pub fn advance(&mut self, delta: Duration) {
        self.now_ms = self.now_ms.saturating_add(delta.as_millis() as u64);
    }
}

/// 进入中的 overlay：所有后代元素共享同一份变换与透明度。
#[derive(Clone, Copy, Debug)]
pub(super) struct EnterPaint {
    pub(super) matrix: PaintMatrix,
    pub(super) opacity: f32,
}

/// `slide-from` 的解析结果：元素从哪条边滑入与滑出。
///
/// `Start`/`End` 是行内逻辑边，按环境方向解析；其余是物理边。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlideSide {
    Start,
    End,
    Left,
    Right,
    Top,
    Bottom,
}

impl SlideSide {
    /// 按 canonical 名称解析；未知名称返回 `None`。
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value {
            "start" => Some(Self::Start),
            "end" => Some(Self::End),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }

    /// 进入起点相对最终位置的绘制平移。
    ///
    /// 距离是元素自身的边框盒宽或高：面板因此完整地从边缘外滑入。逻辑边
    /// 在 RTL 中指向另一侧。
    pub(super) fn offset(self, rect: Rect, direction: Direction) -> Point {
        let width = rect.width;
        let height = rect.height;
        match self {
            Self::Start if direction.is_rtl() => Point::new(width, 0.0),
            Self::Start => Point::new(-width, 0.0),
            Self::End if direction.is_rtl() => Point::new(-width, 0.0),
            Self::End => Point::new(width, 0.0),
            Self::Left => Point::new(-width, 0.0),
            Self::Right => Point::new(width, 0.0),
            Self::Top => Point::new(0.0, -height),
            Self::Bottom => Point::new(0.0, height),
        }
    }
}

/// 一个元素的 paint 过渡状态。
struct StyleTrack {
    from: ResolvedStyle,
    to: ResolvedStyle,
    from_transform: Option<CascadeTransform>,
    to_transform: Option<CascadeTransform>,
    start_ms: u64,
    duration_ms: u32,
    easing: zenui_style::token::CubicBezier,
    exact_easing: Option<TransitionEasing>,
    properties: TransitionPropertyMask,
}

impl StyleTrack {
    fn settled(style: ResolvedStyle, transform: Option<CascadeTransform>, now_ms: u64) -> Self {
        Self {
            from: style,
            to: style,
            from_transform: transform.clone(),
            to_transform: transform,
            start_ms: now_ms,
            duration_ms: 0,
            // 零时长不读取曲线；用内建 standard 值填满字段。
            easing: zenui_style::token::CubicBezier::new(400, 0, 200, 1_000),
            exact_easing: None,
            properties: TransitionPropertyMask::ALL,
        }
    }

    fn end_ms(&self) -> u64 {
        self.start_ms.saturating_add(u64::from(self.duration_ms))
    }

    fn is_running(&self, now_ms: u64) -> bool {
        self.duration_ms > 0 && now_ms < self.end_ms()
    }

    fn eased_progress(&self, now_ms: u64) -> f32 {
        let elapsed = now_ms - self.start_ms;
        let progress = (elapsed as f64 / f64::from(self.duration_ms)) as f32;
        if let Some(te) = self.exact_easing {
            sample_cubic_bezier_f64(
                te.x1.to_f64(),
                te.y1.to_f64(),
                te.x2.to_f64(),
                te.y2.to_f64(),
                progress,
            )
        } else {
            self.easing.sample(progress)
        }
    }

    fn sample(&self, now_ms: u64) -> (ResolvedStyle, SampledTransform) {
        if !self.is_running(now_ms) {
            return (
                self.to,
                SampledTransform::from_pair(self.to.transform(), self.to_transform.clone()),
            );
        }
        let eased = self.eased_progress(now_ms);
        let style = self.from.interpolate_paint(self.to, eased, self.properties);
        let transform = if self.properties.contains(TransitionPropertyMask::TRANSFORM)
            && (self.from_transform.is_some() || self.to_transform.is_some())
        {
            SampledTransform::Blend {
                from: self.from_transform.clone(),
                from_legacy: self.from.transform(),
                to: self.to_transform.clone(),
                to_legacy: self.to.transform(),
                progress: eased,
            }
        } else {
            SampledTransform::from_pair(style.transform(), self.to_transform.clone())
        };
        (style, transform)
    }

    /// 供中途改目标时捕获当前已插值起点（平坦化级联变换与非线性圆角，避免递归嵌套或跳变）。
    fn snapshot_current(
        &self,
        now_ms: u64,
        rect: Rect,
        transform_ref_box: Rect,
    ) -> (ResolvedStyle, Option<CascadeTransform>) {
        if !self.is_running(now_ms) {
            return (self.to, self.to_transform.clone());
        }
        let eased = self.eased_progress(now_ms);
        let mut style = self.from.interpolate_paint(self.to, eased, self.properties);
        style.snapshot_radius_for_retarget(rect.width, rect.height);
        let transform = if !self.properties.contains(TransitionPropertyMask::TRANSFORM) {
            self.to_transform.clone()
        } else if self.from_transform.is_none() && self.to_transform.is_none() {
            None
        } else {
            flatten_matching_cascade_blend(
                self.from_transform.as_ref(),
                self.from.transform(),
                self.to_transform.as_ref(),
                self.to.transform(),
                eased,
            )
            .or_else(|| {
                let local = interpolate_transform_local(
                    self.from_transform.as_ref(),
                    self.from.transform(),
                    self.to_transform.as_ref(),
                    self.to.transform(),
                    transform_ref_box,
                    eased,
                );
                Some(CascadeTransform::from_matrix(local))
            })
        };
        (style, transform)
    }
}

/// 检查在 `mask` 门控范围内是否存在至少一项实际变化的绘制属性，避免非过渡属性变化时
/// 误启动空闲动画帧循环。
fn paint_differs_in_mask(
    from: ResolvedStyle,
    to: ResolvedStyle,
    from_transform: Option<&CascadeTransform>,
    to_transform: Option<&CascadeTransform>,
    mask: TransitionPropertyMask,
) -> bool {
    (mask.contains(TransitionPropertyMask::BACKGROUND_COLOR)
        && from.background() != to.background())
        || (mask.contains(TransitionPropertyMask::COLOR) && from.text_color() != to.text_color())
        || (mask.contains(TransitionPropertyMask::BORDER_COLOR)
            && from.border_color() != to.border_color())
        || (mask.contains(TransitionPropertyMask::OUTLINE_COLOR)
            && from.outline_color() != to.outline_color())
        || (mask.contains(TransitionPropertyMask::OPACITY) && from.opacity() != to.opacity())
        || (mask.contains(TransitionPropertyMask::BORDER_RADIUS)
            && (from.radius() != to.radius()
                || from.is_radius_full() != to.is_radius_full()
                || from.radius_lp() != to.radius_lp()
                || from.radius_blend() != to.radius_blend()))
        || (mask.contains(TransitionPropertyMask::BOX_SHADOW) && from.shadow() != to.shadow())
        || (mask.contains(TransitionPropertyMask::TRANSFORM)
            && (from.transform() != to.transform() || from_transform != to_transform))
}

/// overlay 的动画状态：进入中或退出中的时间与曲线。
#[derive(Clone, Copy, Debug)]
struct OverlayAnimation {
    start_ms: u64,
    duration_ms: u32,
    easing: zenui_style::token::CubicBezier,
    exact_easing: Option<TransitionEasing>,
}

impl OverlayAnimation {
    fn from_transition(start_ms: u64, transition: PaintTransition) -> Self {
        Self {
            start_ms,
            duration_ms: transition.duration_millis(),
            easing: transition.easing(),
            exact_easing: transition.exact_easing(),
        }
    }

    fn end_ms(self) -> u64 {
        self.start_ms.saturating_add(u64::from(self.duration_ms))
    }

    fn is_running(self, now_ms: u64) -> bool {
        self.duration_ms > 0 && now_ms < self.end_ms()
    }

    fn progress(self, now_ms: u64) -> f32 {
        if !self.is_running(now_ms) {
            return 1.0;
        }
        let elapsed = now_ms - self.start_ms;
        let p = (elapsed as f64 / f64::from(self.duration_ms)) as f32;
        if let Some(te) = self.exact_easing {
            sample_cubic_bezier_f64(
                te.x1.to_f64(),
                te.y1.to_f64(),
                te.x2.to_f64(),
                te.y2.to_f64(),
                p,
            )
        } else {
            self.easing.sample(p)
        }
    }
}

/// 本帧采样得到的循环动画变换与不透明度系数。
#[derive(Clone, Copy, Debug)]
pub(super) struct SampledLoopFrame {
    pub(super) rotation: Option<PaintTransform>,
    pub(super) opacity: f32,
}

struct RetainedTransform {
    parent: u32,
    owner: Option<NodeId>,
    local: PaintMatrix,
    has_declared_transform: bool,
    is_scroll_node: bool,
    is_slide_target: bool,
}

struct RetainedClip {
    parent: u32,
    transform_idx: u32,
    local_offset: Point,
    shape: ClipShape,
    is_clip_path: bool,
    owner_effect: Option<u32>,
}

struct RetainedEffect {
    parent: u32,
    group_key: EffectGroupKey,
    transform_idx: u32,
    local_offset: Point,
    clip_idx: u32,
    opacity: f32,
    clip_path: Option<Arc<ResolvedClipPath>>,
    mix_blend_mode: zenui_style::cascade::BlendModeVal,
    filter_ops: Option<Arc<[zenui_style::cascade::FilterOp]>>,
    isolation: bool,
    is_backdrop_root: bool,
}

struct RetainedItem {
    key: DisplayItemKey,
    owner_id: Option<NodeId>,
    transform_idx: u32,
    clip_idx: u32,
    effect_idx: u32,
    local_offset: Point,
    has_filter_op: bool,
    payload: DisplayPayload,
}

/// 保留的 overlay 子树属性树与展示列表切片（共享 `Arc<PaintElement>`，退出时零深拷贝嫁接）。
#[derive(Default)]
struct RetainedOverlaySubtree {
    /// 局部下标 `1..` 对应的变换节点（`0` 隐式指向退出根节点）。
    transforms: Vec<RetainedTransform>,
    /// 局部下标 `1..` 对应的裁剪节点（`0` 隐式指向 `ClipId::ROOT`）。
    clips: Vec<RetainedClip>,
    /// 局部下标 `1..` 对应的效果节点（`0` 隐式指向退出效果根节点）。
    effects: Vec<RetainedEffect>,
    /// 子树内带 `slide-from` 标记的节点出场偏移（退出时直接叠加到对应 `TransformNode`）。
    slides: HashMap<NodeId, Point>,
    items: Vec<RetainedItem>,
}

/// 上一帧仍在打开的 overlay 子树；退出时从这里恢复属性树与绘制记录。
struct OverlayRetention {
    origin: Point,
    transition: Option<PaintTransition>,
    subtree: RetainedOverlaySubtree,
    /// 子树至少有一个非零滑动偏移；退出时跳过整根缩放。
    slide: bool,
    /// 打开时沿逻辑树向上的祖先链，用于在 overlay 节点已被条件卸载后仍检测祖先变为 `display: none`。
    ancestors: Vec<NodeId>,
}

/// 一个正在退出的 overlay。
struct OverlayExit {
    root: NodeId,
    origin: Point,
    animation: OverlayAnimation,
    subtree: RetainedOverlaySubtree,
    /// 源 overlay 子树有滑动标记；退出只淡出，不缩放。
    slide: bool,
    /// 源 overlay 打开时的逻辑祖先链；任一存活祖先变为 `display: none` 时立即中止退出动画。
    ancestors: Vec<NodeId>,
}

/// 每棵树的动画状态：时钟、paint 过渡与 overlay 生命周期。
///
/// 状态随 `SceneCache` 与窗口树同生共死；节点消失后轨迹在下一次构建被清理。
pub(super) struct Motion {
    ticker: Ticker,
    tracks: HashMap<NodeId, StyleTrack>,
    retention: HashMap<NodeId, OverlayRetention>,
    entering: HashMap<NodeId, OverlayAnimation>,
    exits: Vec<OverlayExit>,
    /// 本帧每个带 `slide-from` 的元素在最终几何上的出场偏移。
    ///
    /// 发射时记录，`retain` 用祖先链把偏移展开到每条绘制记录，退出阶段
    /// 因此不需要重新读取快照或布局。
    slide_offsets: HashMap<NodeId, Point>,
    /// 本帧打开的 intrinsic overlay 根；保持发射顺序，退出与保留顺序因此
    /// 与 z/逻辑顺序一致且跨运行确定。
    current_roots: Vec<NodeId>,
    touched: HashSet<NodeId>,
    /// 本帧是否有元素采样了循环动画；它决定 `is_animating` 与帧间隔。
    looping: bool,
    seen_build: bool,
    /// 本帧完成进入阶段的 overlay 根。
    entered: Vec<NodeId>,
    /// 本帧完成退出阶段的 overlay 根。
    exited: Vec<NodeId>,
}

impl Motion {
    pub(super) fn new() -> Self {
        Self {
            ticker: Ticker::new(),
            tracks: HashMap::new(),
            retention: HashMap::new(),
            entering: HashMap::new(),
            exits: Vec::new(),
            slide_offsets: HashMap::new(),
            current_roots: Vec::new(),
            touched: HashSet::new(),
            looping: false,
            seen_build: false,
            entered: Vec::new(),
            exited: Vec::new(),
        }
    }

    pub(super) const fn ticker(&self) -> Ticker {
        self.ticker
    }

    pub(super) fn advance(&mut self, delta: Duration) {
        self.ticker.advance(delta);
    }

    /// 丢弃 overlay 进入/退出记录与保留帧。
    ///
    /// 窗口隐藏或最终关闭后不会再有动画帧唤醒：继续保留退出记录会让重新
    /// 显示的第一帧画出已经逻辑关闭的子树，保留的进入状态也会从旧进度继续。
    /// 下一次构建按首次构建处理，直接呈现最终状态。
    pub(super) fn clear_overlay_lifecycle(&mut self) {
        self.entering.clear();
        self.exits.clear();
        self.retention.clear();
        self.current_roots.clear();
        self.slide_offsets.clear();
        self.entered.clear();
        self.exited.clear();
        self.seen_build = false;
    }

    /// 开始一次构建：根据上一帧的 open overlay 根决定进入/退出。
    ///
    /// 首帧不产生进入动画：已经打开的界面直接呈现最终状态。退出动画只覆盖
    /// 上一帧确实绘制过的 intrinsic overlay；没有过渡声明、时长零、减少动态
    /// 或高对比度时直接卸载。
    pub(super) fn begin(
        &mut self,
        env: &SceneEnv,
        roots: &[(NodeId, TaffyNodeId)],
        layout: &RetainedLayout,
    ) {
        let now = self.ticker.now_millis();
        let enabled = animations_allowed(env);
        // 循环动画的采样发生在本次构建的发射阶段；先清空上一帧的活动标记。
        self.looping = false;
        // 发射阶段重新记录；退出保留只读本帧的偏移。
        self.slide_offsets.clear();
        self.entered.clear();
        self.exited.clear();
        let current: Vec<NodeId> = roots.iter().map(|(id, _)| *id).collect();
        let previous = std::mem::replace(&mut self.current_roots, current.clone());
        if !enabled {
            // 系统偏好关闭动画：进行中的进入/退出直接完成，不留下一个
            // 等待不会再到来的动画帧的阶段。
            self.entered.extend(self.entering.keys().copied());
            self.exited.extend(self.exits.iter().map(|exit| exit.root));
            for root in &current {
                if !previous.contains(root) {
                    self.entered.push(*root);
                }
            }
            for root in &previous {
                if !current.contains(root) {
                    self.exited.push(*root);
                }
            }
            self.entering.clear();
            self.exits.clear();
        } else if self.seen_build {
            for (root, node) in roots {
                if !previous.contains(root) {
                    // 重新打开取消同一根的退出。
                    self.exits.retain(|exit| exit.root != *root);
                    let transition = layout
                        .meta
                        .get(node)
                        .and_then(|meta| meta.resolved)
                        .and_then(ResolvedStyle::transition);
                    if let Some(transition) = transition
                        && transition.duration_millis() > 0
                        && !self.entering.contains_key(root)
                    {
                        self.entering
                            .insert(*root, OverlayAnimation::from_transition(now, transition));
                    } else {
                        // 没有过渡或时长为零：本帧就是最终状态。
                        self.entered.push(*root);
                    }
                }
            }
            for root in previous {
                if self.current_roots.contains(&root) {
                    continue;
                }
                self.entering.remove(&root);
                let retention = self.retention.remove(&root);
                // 逻辑祖先变为 `display: none` 时立即从界面移除，绝不启动 overlay 退出动画
                // （即使 overlay 节点自身已在同一 delta 中被条件移除，也通过保留的祖先链检查）。
                let hidden_by_ancestor = layout.is_in_display_none_subtree(root)
                    || retention.as_ref().is_some_and(|retained| {
                        retained
                            .ancestors
                            .iter()
                            .any(|&ancestor| layout.is_in_display_none_subtree(ancestor))
                    });
                if hidden_by_ancestor {
                    self.exited.push(root);
                    continue;
                }
                let Some(retention) = retention else {
                    // 从未绘制过的根也报告一次完成，避免状态机停在 Closing。
                    self.exited.push(root);
                    continue;
                };
                let Some(transition) = retention.transition else {
                    self.exited.push(root);
                    continue;
                };
                if transition.duration_millis() == 0 {
                    self.exited.push(root);
                    continue;
                }
                self.exits.push(OverlayExit {
                    root,
                    origin: retention.origin,
                    animation: OverlayAnimation::from_transition(now, transition),
                    subtree: retention.subtree,
                    slide: retention.slide,
                    ancestors: retention.ancestors,
                });
            }
        } else {
            // 首次构建：已经打开的根直接呈现最终状态，进入阶段立即完成。
            self.entered.extend(self.current_roots.iter().copied());
        }
        self.seen_build = true;
        // 已经结束的退出或祖先变为 `display: none` 的退出不再参与绘制；持续中的退出保留到 `append_exits`。
        let mut finished_exits = Vec::new();
        self.exits.retain(|exit| {
            let hidden = layout.is_in_display_none_subtree(exit.root)
                || exit
                    .ancestors
                    .iter()
                    .any(|&ancestor| layout.is_in_display_none_subtree(ancestor));
            if !hidden && exit.animation.is_running(now) {
                true
            } else {
                finished_exits.push(exit.root);
                false
            }
        });
        self.exited.extend(finished_exits);
        let mut finished_enters = Vec::new();
        self.entering.retain(|root, animation| {
            if animation.is_running(now) {
                true
            } else {
                finished_enters.push(*root);
                false
            }
        });
        self.entered.extend(finished_enters);
    }

    /// 当前是否存在任何已登记的 paint 过渡轨迹（用于布局包含块同步快路径判断）。
    pub(super) fn has_tracks(&self) -> bool {
        !self.tracks.is_empty()
    }

    /// 迭代当前已登记 paint 过渡轨迹的节点身份。
    pub(super) fn track_node_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.tracks.keys().copied()
    }

    /// 预判指定元素在本帧采样后是否因进行中的变换过渡仍需维持 `has_declared_transform`
    /// （从而保持层叠上下文与 `position: fixed` 包含块直至过渡落稳）。
    pub(super) fn has_active_transform_transition(
        &self,
        id: NodeId,
        target: ResolvedStyle,
        target_transform: Option<&CascadeTransform>,
        env: &SceneEnv,
    ) -> bool {
        let Some(track) = self.tracks.get(&id) else {
            return false;
        };
        let now = self.ticker.now_millis();
        if track.to == target && track.to_transform.as_ref() == target_transform {
            return track.is_running(now)
                && track.properties.contains(TransitionPropertyMask::TRANSFORM)
                && (track.from.has_declared_transform() || track.to.has_declared_transform());
        }
        let Some(transition) = target.transition().filter(|transition| {
            animations_allowed(env)
                && transition.duration_millis() > 0
                && transition
                    .properties()
                    .contains(TransitionPropertyMask::TRANSFORM)
        }) else {
            return false;
        };
        let current_has_transform = if track.is_running(now)
            && track.properties.contains(TransitionPropertyMask::TRANSFORM)
        {
            track.from.has_declared_transform() || track.to.has_declared_transform()
        } else {
            track.to.has_declared_transform()
        };
        if !(current_has_transform || target.has_declared_transform()) {
            return false;
        }
        if track.is_running(now) {
            true
        } else {
            paint_differs_in_mask(
                track.to,
                target,
                track.to_transform.as_ref(),
                target_transform,
                transition.properties(),
            )
        }
    }

    /// 解析一个元素本帧的绘制样式；目标变化时按新样式的过渡声明开始或跳变。
    ///
    /// 只为声明了非零过渡的元素保存轨迹：没有声明的元素直接取目标值，避免
    /// 大列表为每个节点常驻一份 `ResolvedStyle`。声明在目标变化之后才加入时
    /// 没有可插值的起点，与未声明一样直接使用目标值。
    pub(super) fn style(
        &mut self,
        id: NodeId,
        rect: Rect,
        transform_ref_box: Rect,
        target: ResolvedStyle,
        target_transform: Option<CascadeTransform>,
        env: &SceneEnv,
    ) -> (ResolvedStyle, SampledTransform) {
        self.touched.insert(id);
        let now = self.ticker.now_millis();
        let transition = target.transition().filter(|transition| {
            animations_allowed(env)
                && transition.duration_millis() > 0
                && transition.properties() != TransitionPropertyMask::NONE
        });
        let (current, current_transform) = match self.tracks.get_mut(&id) {
            None => {
                if transition.is_some() {
                    self.tracks.insert(
                        id,
                        StyleTrack::settled(target, target_transform.clone(), now),
                    );
                }
                return (
                    target,
                    SampledTransform::from_pair(target.transform(), target_transform),
                );
            }
            Some(track) if track.to == target && track.to_transform == target_transform => {
                return track.sample(now);
            }
            Some(track) => track.snapshot_current(now, rect, transform_ref_box),
        };
        let Some(transition) = transition else {
            self.tracks.remove(&id);
            return (
                target,
                SampledTransform::from_pair(target.transform(), target_transform),
            );
        };
        let mask = transition.properties();
        if !paint_differs_in_mask(
            current,
            target,
            current_transform.as_ref(),
            target_transform.as_ref(),
            mask,
        ) {
            self.tracks.insert(
                id,
                StyleTrack::settled(target, target_transform.clone(), now),
            );
            return (
                target,
                SampledTransform::from_pair(target.transform(), target_transform),
            );
        }
        let track = StyleTrack {
            from: current,
            to: target,
            from_transform: current_transform,
            to_transform: target_transform,
            start_ms: now,
            duration_ms: transition.duration_millis(),
            easing: transition.easing(),
            exact_easing: transition.exact_easing(),
            properties: mask,
        };
        // 在起始帧（`t = 0`）即经 `sample(now)` 门控输出：未列在 `transition-property` 中的属性立即生效。
        let sampled = track.sample(now);
        self.tracks.insert(id, track);
        sampled
    }

    /// 采样一个元素的循环动画。
    ///
    /// 返回本次构建的附加旋转与不透明度系数。减少动态或高对比度时不采样：
    /// 元素直接使用声明值与静止不透明度，同时不参与帧调度。
    pub(super) fn loop_frame(
        &mut self,
        style: ResolvedStyle,
        env: &SceneEnv,
    ) -> Option<SampledLoopFrame> {
        let animation = style.animation();
        if !animation.is_running() || !animations_allowed(env) {
            return None;
        }
        if let Some(period_ms) = style.loop_period_ms() {
            if period_ms == 0 {
                return None;
            }
            self.looping = true;
            let phase = ((self.ticker.now_millis() % u64::from(period_ms)) as f64
                / f64::from(period_ms)) as f32;
            let te = style.loop_easing().unwrap_or(TransitionEasing::EASE);
            let sample_ease = |p: f32| {
                sample_cubic_bezier_f64(
                    te.x1.to_f64(),
                    te.y1.to_f64(),
                    te.x2.to_f64(),
                    te.y2.to_f64(),
                    p,
                )
            };
            return Some(match animation {
                LoopAnimation::None => SampledLoopFrame {
                    rotation: None,
                    opacity: 1.0,
                },
                LoopAnimation::Spin => SampledLoopFrame {
                    rotation: Some(PaintTransform::rotate(sample_ease(phase) * 360.0)),
                    opacity: 1.0,
                },
                LoopAnimation::Pulse => {
                    let opacity = if phase <= 0.5 {
                        1.0 - 0.5 * sample_ease(phase * 2.0)
                    } else {
                        0.5 + 0.5 * sample_ease((phase - 0.5) * 2.0)
                    };
                    SampledLoopFrame {
                        rotation: None,
                        opacity: opacity.clamp(0.0, 1.0),
                    }
                }
            });
        }
        self.looping = true;
        let frame = animation.sample(self.ticker.now());
        Some(SampledLoopFrame {
            rotation: frame.rotation(),
            opacity: frame.opacity(),
        })
    }

    /// overlay 根的进入状态；不在进入中或已经完成时返回 `None`。
    ///
    /// `slide` 为真时根只淡入、不缩放：平移由标记子树自己完成，整根缩放
    /// 会把滑入起点拉回视口内，破坏边缘滑入。
    pub(super) fn enter(&mut self, root: NodeId, origin: Point, slide: bool) -> Option<EnterPaint> {
        let animation = *self.entering.get(&root)?;
        let now = self.ticker.now_millis();
        if !animation.is_running(now) {
            return None;
        }
        let progress = animation.progress(now);
        Some(EnterPaint {
            matrix: if slide {
                PaintMatrix::IDENTITY
            } else {
                PaintMatrix::overlay_enter(origin, progress)
            },
            opacity: progress.clamp(0.0, 1.0),
        })
    }

    /// 把仍在退出的 overlay 子树以独立效果组嫁接到当前帧属性树与展示列表。
    ///
    /// 这些条目不在元素列表里：退出阶段不可命中，也不进入辅助功能树；整体挂在单一
    /// 组级不透明度 `EffectNode` 下淡出，消除重叠子节点互相透出。
    pub(super) fn append_exits(&mut self, scene: &mut Scene) {
        let now = self.ticker.now_millis();
        self.exits.retain(|exit| exit.animation.is_running(now));
        let mut appended = false;
        for exit in &self.exits {
            if exit.subtree.items.is_empty() {
                continue;
            }
            appended = true;
            let progress = exit.animation.progress(now);
            let exit_opacity = (1.0 - progress).clamp(0.0, 1.0);
            let exit_matrix = if exit.slide {
                PaintMatrix::IDENTITY
            } else {
                PaintMatrix::overlay_exit(exit.origin, progress)
            };
            graft_exit_subtree(
                scene,
                exit.root,
                &exit.subtree,
                exit_matrix,
                exit_opacity,
                progress,
            );
        }
        if appended {
            scene
                .property_trees
                .effects
                .finalize(&scene.property_trees.transforms);
            if let Some(root_span) = scene.display_list.effect_spans.first_mut() {
                root_span.item_end = scene.display_list.items.len() as u32;
                root_span.chunk_end = scene.display_list.chunks.len() as u32;
            }
            for span in &mut scene.display_list.effect_spans {
                span.world_bounds = scene
                    .property_trees
                    .effects
                    .get(span.effect_id)
                    .subtree_world_bounds;
            }
        }
    }

    /// 记录本帧仍在打开的 overlay 子树，供下一次退出使用。
    pub(super) fn retain(&mut self, scene: &Scene, layout: &RetainedLayout) {
        self.retention.clear();
        for root in &self.current_roots {
            let Some(element) = scene.node(*root) else {
                continue;
            };
            let origin = element.placement().map_or_else(
                || {
                    Point::new(
                        element.rect().x + element.rect().width / 2.0,
                        element.rect().y + element.rect().height / 2.0,
                    )
                },
                |placement| {
                    Point::new(
                        element.rect().x + placement.transform_origin().x,
                        element.rect().y + placement.transform_origin().y,
                    )
                },
            );
            let subtree = extract_overlay_subtree(scene, *root, &self.slide_offsets);
            let window_frame = subtree.items.iter().any(|item| {
                matches!(
                    &item.payload,
                    DisplayPayload::Element { element, .. }
                        if item.owner_id == Some(*root) && element.window_frame_overlay
                )
            });
            let slide = window_frame
                || subtree
                    .slides
                    .values()
                    .any(|offset| offset.x != 0.0 || offset.y != 0.0);
            let ancestors = layout.logical_ancestors(*root);
            self.retention.insert(
                *root,
                OverlayRetention {
                    origin,
                    transition: element.resolved_style().transition(),
                    subtree,
                    slide,
                    ancestors,
                },
            );
        }
    }

    /// 记录一个带 `slide-from` 的元素在最终几何上的出场偏移。
    pub(super) fn record_slide(&mut self, id: NodeId, offset: Point) {
        self.slide_offsets.insert(id, offset);
    }

    /// 结束一次构建：清理轨迹并报告活动动画与下一帧时间。
    pub(super) fn finish(&mut self, scene: &mut Scene) {
        let now = self.ticker.now_millis();
        self.tracks.retain(|id, _| self.touched.contains(id));
        self.touched.clear();
        let mut deadline: Option<u64> = None;
        for track in self.tracks.values() {
            if track.is_running(now) {
                deadline = Some(deadline.map_or(track.end_ms(), |end| end.max(track.end_ms())));
            }
        }
        for animation in self.entering.values() {
            if animation.is_running(now) {
                deadline =
                    Some(deadline.map_or(animation.end_ms(), |end| end.max(animation.end_ms())));
            }
        }
        let mut exiting = Vec::new();
        for exit in &self.exits {
            if exit.animation.is_running(now) {
                exiting.push(exit.root);
                deadline = Some(deadline.map_or(exit.animation.end_ms(), |end| {
                    end.max(exit.animation.end_ms())
                }));
            }
        }
        scene.exiting_overlay_roots = exiting;
        scene.entered_overlay_roots = std::mem::take(&mut self.entered);
        scene.exited_overlay_roots = std::mem::take(&mut self.exited);
        scene.animating = deadline.is_some();
        scene.frame_delay = deadline.map(|end| {
            let remaining = Duration::from_millis(end.saturating_sub(now));
            remaining.min(MOTION_FRAME_INTERVAL)
        });
        // 循环动画没有结束时刻：只要本帧有元素采样，就按帧间隔持续调度。
        if self.looping {
            scene.animating = true;
            scene.frame_delay = Some(scene.frame_delay.map_or(MOTION_FRAME_INTERVAL, |delay| {
                delay.min(MOTION_FRAME_INTERVAL)
            }));
        }
    }
}

/// 系统偏好是否允许动画：减少动态或高对比度都直接使用最终值。
fn animations_allowed(env: &SceneEnv) -> bool {
    !env.reduced_motion() && !env.high_contrast()
}

/// 从已组装场景中提取单个打开 overlay 根的属性树切片与共享绘制条目。
fn extract_overlay_subtree(
    scene: &Scene,
    root: NodeId,
    slide_offsets: &HashMap<NodeId, Point>,
) -> RetainedOverlaySubtree {
    let mut subtree = RetainedOverlaySubtree::default();
    let pt = &scene.property_trees;
    let mut t_map: HashMap<TransformId, u32> = HashMap::from([(TransformId::ROOT, 0)]);
    let mut c_map: HashMap<ClipId, u32> = HashMap::from([(ClipId::ROOT, 0)]);
    let mut e_map: HashMap<EffectId, u32> = HashMap::from([(EffectId::ROOT, 0)]);

    fn intern_transform(
        old: TransformId,
        pt: &super::PropertyTrees,
        t_map: &mut HashMap<TransformId, u32>,
        out: &mut Vec<RetainedTransform>,
    ) -> u32 {
        if let Some(&idx) = t_map.get(&old) {
            return idx;
        }
        let node = pt.transforms.get(old);
        let parent = node
            .parent
            .map_or(0, |p| intern_transform(p, pt, t_map, out));
        let idx = (out.len() + 1) as u32;
        out.push(RetainedTransform {
            parent,
            owner: node.owner,
            local: node.local,
            has_declared_transform: node.has_declared_transform,
            is_scroll_node: node.is_scroll_node,
            is_slide_target: node.is_slide_target,
        });
        t_map.insert(old, idx);
        idx
    }

    fn intern_effect(
        old: EffectId,
        pt: &super::PropertyTrees,
        t_map: &mut HashMap<TransformId, u32>,
        e_map: &mut HashMap<EffectId, u32>,
        t_out: &mut Vec<RetainedTransform>,
        e_out: &mut Vec<RetainedEffect>,
        e_old_clips: &mut Vec<ClipId>,
    ) -> u32 {
        if let Some(&idx) = e_map.get(&old) {
            return idx;
        }
        let node = pt.effects.get(old);
        let parent = node.parent.map_or(0, |p| {
            intern_effect(p, pt, t_map, e_map, t_out, e_out, e_old_clips)
        });
        let transform_idx = intern_transform(node.transform_id, pt, t_map, t_out);
        let idx = (e_out.len() + 1) as u32;
        e_out.push(RetainedEffect {
            parent,
            group_key: node.group_key,
            transform_idx,
            local_offset: node.local_offset,
            clip_idx: 0,
            opacity: node.opacity,
            clip_path: node.clip_path.clone(),
            mix_blend_mode: node.mix_blend_mode,
            filter_ops: node.filter_ops.clone(),
            isolation: node.isolation,
            is_backdrop_root: node.is_backdrop_root,
        });
        e_old_clips.push(node.clip_id);
        e_map.insert(old, idx);
        idx
    }

    fn intern_clip(
        old: ClipId,
        pt: &super::PropertyTrees,
        t_map: &mut HashMap<TransformId, u32>,
        c_map: &mut HashMap<ClipId, u32>,
        e_map: &HashMap<EffectId, u32>,
        t_out: &mut Vec<RetainedTransform>,
        c_out: &mut Vec<RetainedClip>,
    ) -> u32 {
        if let Some(&idx) = c_map.get(&old) {
            return idx;
        }
        let node = pt.clips.get(old);
        let parent = node
            .parent
            .map_or(0, |p| intern_clip(p, pt, t_map, c_map, e_map, t_out, c_out));
        let transform_idx = intern_transform(node.transform_id, pt, t_map, t_out);
        let owner_effect = node.owner_effect.and_then(|oe| e_map.get(&oe).copied());
        let idx = (c_out.len() + 1) as u32;
        c_out.push(RetainedClip {
            parent,
            transform_idx,
            local_offset: node.local_offset,
            shape: node.shape.clone(),
            is_clip_path: node.is_clip_path,
            owner_effect,
        });
        c_map.insert(old, idx);
        idx
    }

    let mut e_old_clips = Vec::new();
    let matching: Vec<&DisplayItem> = scene
        .display_list
        .items
        .iter()
        .filter(|item| item.owner_id.is_some_and(|id| is_within(scene, id, root)))
        .collect();
    if matching.is_empty() {
        return subtree;
    }

    // 先收集全部 EffectId，以便随后 intern ClipId 时 `owner_effect` 均已在表内。
    for item in &matching {
        intern_effect(
            item.effect_id,
            pt,
            &mut t_map,
            &mut e_map,
            &mut subtree.transforms,
            &mut subtree.effects,
            &mut e_old_clips,
        );
    }
    for (idx, old_clip) in e_old_clips.iter().copied().enumerate() {
        let clip_idx = intern_clip(
            old_clip,
            pt,
            &mut t_map,
            &mut c_map,
            &e_map,
            &mut subtree.transforms,
            &mut subtree.clips,
        );
        subtree.effects[idx].clip_idx = clip_idx;
    }
    for item in matching {
        let transform_idx =
            intern_transform(item.transform_id, pt, &mut t_map, &mut subtree.transforms);
        let clip_idx = intern_clip(
            item.clip_id,
            pt,
            &mut t_map,
            &mut c_map,
            &e_map,
            &mut subtree.transforms,
            &mut subtree.clips,
        );
        let effect_idx = e_map[&item.effect_id];
        subtree.items.push(RetainedItem {
            key: item.key,
            owner_id: item.owner_id,
            transform_idx,
            clip_idx,
            effect_idx,
            local_offset: item.local_offset,
            has_filter_op: item.has_filter_op,
            payload: item.payload.clone(),
        });
    }
    for (&node_id, &offset) in slide_offsets {
        if is_within(scene, node_id, root) && (offset.x != 0.0 || offset.y != 0.0) {
            subtree.slides.insert(node_id, offset);
        }
    }
    subtree
}

/// 将保留的退出 overlay 子树嫁接到当前帧 `PropertyTrees` 与 `DisplayList`。
fn graft_exit_subtree(
    scene: &mut Scene,
    root: NodeId,
    subtree: &RetainedOverlaySubtree,
    exit_matrix: PaintMatrix,
    exit_opacity: f32,
    progress: f32,
) {
    let pt = &mut scene.property_trees;
    let exit_tid = if exit_matrix.is_identity() {
        TransformId::ROOT
    } else {
        pt.transforms.push(
            TransformId::ROOT,
            Some(root),
            exit_matrix,
            exit_matrix,
            false,
            false,
            false,
        )
    };
    let exit_eid = pt.effects.push(
        &pt.transforms,
        EffectId::ROOT,
        EffectGroupKey::ExitOverlay(root),
        exit_tid,
        Point::ZERO,
        ClipId::ROOT,
        exit_opacity,
        None,
        zenui_style::cascade::BlendModeVal::Normal,
        None,
        true,
        true,
    );

    let mut t_remap = Vec::with_capacity(subtree.transforms.len() + 1);
    t_remap.push(exit_tid);
    for t in &subtree.transforms {
        let parent = t_remap[t.parent as usize];
        // 仅对带 `slide-from` 标记的真实元素主变换节点叠加滑出平移，避免伪元素二次平移。
        let local = if t.is_slide_target
            && let Some(owner) = t.owner
            && let Some(&offset) = subtree.slides.get(&owner)
        {
            PaintMatrix::translate(offset.x * progress, offset.y * progress).then(t.local)
        } else {
            t.local
        };
        let id = pt.transforms.push(
            parent,
            t.owner,
            local,
            local,
            t.has_declared_transform,
            t.is_scroll_node,
            t.is_slide_target,
        );
        t_remap.push(id);
    }

    // `EffectNode` 先用占位 `ClipId::ROOT` 推入，待 `ClipNode` 映射完成后回填精确 `clip_id`，
    // 同时保证 `ClipNode.owner_effect` 在推入时已能指向最终 `EffectId`。
    let mut e_remap = Vec::with_capacity(subtree.effects.len() + 1);
    e_remap.push(exit_eid);
    for e in &subtree.effects {
        let parent = e_remap[e.parent as usize];
        let tid = t_remap[e.transform_idx as usize];
        let id = pt.effects.push(
            &pt.transforms,
            parent,
            e.group_key,
            tid,
            e.local_offset,
            ClipId::ROOT,
            e.opacity,
            e.clip_path.clone(),
            e.mix_blend_mode,
            e.filter_ops.clone(),
            e.isolation,
            e.is_backdrop_root,
        );
        e_remap.push(id);
    }

    let mut c_remap = Vec::with_capacity(subtree.clips.len() + 1);
    c_remap.push(ClipId::ROOT);
    for c in &subtree.clips {
        let parent = c_remap[c.parent as usize];
        let tid = t_remap[c.transform_idx as usize];
        let owner_effect = c.owner_effect.map(|oe| e_remap[oe as usize]);
        let id = pt.clips.push(
            &pt.transforms,
            parent,
            tid,
            c.local_offset,
            c.shape.clone(),
            c.is_clip_path,
            owner_effect,
        );
        c_remap.push(id);
    }
    for (idx, e) in subtree.effects.iter().enumerate() {
        let mapped_eid = e_remap[idx + 1];
        pt.effects.get_mut(mapped_eid).clip_id = c_remap[e.clip_idx as usize];
    }

    let dl = &mut scene.display_list;
    let exit_span_idx = dl.effect_spans.len() as u32;
    let start_item = dl.items.len() as u32;
    let start_chunk = dl.chunks.len() as u32;
    dl.effect_spans.push(EffectSpan {
        effect_id: exit_eid,
        parent_span: (!dl.effect_spans.is_empty()).then_some(0),
        item_start: start_item,
        item_end: start_item,
        chunk_start: start_chunk,
        chunk_end: start_chunk,
        world_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
    });
    let mut active_spans: Vec<(EffectId, u32)> = vec![(exit_eid, exit_span_idx)];
    let mut force_new_chunk = true;
    let mut chain_buf = Vec::new();

    for item in &subtree.items {
        let mapped_tid = t_remap[item.transform_idx as usize];
        let mapped_cid = c_remap[item.clip_idx as usize];
        let mapped_eid = e_remap[item.effect_idx as usize];

        // 维护严格嵌套的 `EffectSpan` 栈。
        chain_buf.clear();
        let mut cursor = mapped_eid;
        while cursor != exit_eid {
            chain_buf.push(cursor);
            match pt.effects.get(cursor).parent {
                Some(p) => cursor = p,
                None => break,
            }
        }
        chain_buf.push(exit_eid);
        chain_buf.reverse();

        let mut lcp = 0;
        while lcp < active_spans.len()
            && lcp < chain_buf.len()
            && active_spans[lcp].0 == chain_buf[lcp]
        {
            lcp += 1;
        }
        while active_spans.len() > lcp {
            let (_, closed) = active_spans.pop().expect("non-empty span stack");
            let span = &mut dl.effect_spans[closed as usize];
            span.item_end = dl.items.len() as u32;
            span.chunk_end = dl.chunks.len() as u32;
            force_new_chunk = true;
        }
        for &eid in &chain_buf[lcp..] {
            let parent_span = active_spans.last().map(|&(_, s)| s);
            let si = dl.effect_spans.len() as u32;
            dl.effect_spans.push(EffectSpan {
                effect_id: eid,
                parent_span,
                item_start: dl.items.len() as u32,
                item_end: dl.items.len() as u32,
                chunk_start: dl.chunks.len() as u32,
                chunk_end: dl.chunks.len() as u32,
                world_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            });
            active_spans.push((eid, si));
            force_new_chunk = true;
        }

        let local_bounds = match &item.payload {
            DisplayPayload::Element { element, .. } => element.bounds,
            DisplayPayload::Scrollbar(bar) => bar.track(),
        };
        let world_paint_bounds = compute_world_paint_bounds(
            &pt.transforms,
            &pt.clips,
            mapped_tid,
            item.local_offset,
            mapped_cid,
            local_bounds,
        );
        if item.has_filter_op {
            pt.effects.mark_has_filter(mapped_eid);
        }
        pt.effects.include_bounds(mapped_eid, world_paint_bounds);

        let item_idx = dl.items.len() as u32;
        dl.items.push(DisplayItem {
            key: item.key,
            owner_id: item.owner_id,
            scene_element_idx: None,
            transform_id: mapped_tid,
            clip_id: mapped_cid,
            effect_id: mapped_eid,
            local_offset: item.local_offset,
            world_paint_bounds,
            has_filter_op: item.has_filter_op,
            payload: item.payload.clone(),
        });

        let cur_span_chunk_start = active_spans
            .last()
            .map_or(0, |&(_, s)| dl.effect_spans[s as usize].chunk_start);
        let can_extend = !force_new_chunk
            && (dl.chunks.len() as u32) > cur_span_chunk_start
            && dl
                .chunks
                .last()
                .is_some_and(|c| c.effect_id == mapped_eid && c.item_end == item_idx);
        force_new_chunk = false;
        if can_extend {
            let chunk = dl.chunks.last_mut().expect("chunk exists");
            chunk.item_end = item_idx + 1;
            chunk.world_bounds = union_non_empty(chunk.world_bounds, world_paint_bounds);
        } else {
            dl.chunks.push(PaintChunk {
                effect_id: mapped_eid,
                item_start: item_idx,
                item_end: item_idx + 1,
                world_bounds: world_paint_bounds,
            });
        }
    }

    while let Some((_, closed)) = active_spans.pop() {
        let span = &mut dl.effect_spans[closed as usize];
        span.item_end = dl.items.len() as u32;
        span.chunk_end = dl.chunks.len() as u32;
    }
}

/// 元素是否属于 `root` 的绘制子树（含根本身）。
fn is_within(scene: &Scene, node: NodeId, root: NodeId) -> bool {
    let mut current = Some(node);
    while let Some(id) = current {
        if id == root {
            return true;
        }
        let Some(element) = scene.node(id) else {
            return false;
        };
        current = element.parent();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{PaintMatrix, SlideSide, Ticker};
    use crate::layout::geometry::{Point, Rect};
    use zenui_style::{Direction, PaintTransform};

    #[test]
    fn the_ticker_starts_at_zero_and_advances_monotonically() {
        let mut ticker = Ticker::new();
        assert_eq!(ticker.now_millis(), 0);
        ticker.advance(std::time::Duration::from_millis(5));
        ticker.advance(std::time::Duration::from_millis(7));
        assert_eq!(ticker.now_millis(), 12);
        assert_eq!(ticker.now(), std::time::Duration::from_millis(12));
    }

    #[test]
    fn transforms_compose_translation_scale_and_rotation() {
        let origin = Point::new(50.0, 50.0);
        let transform = PaintTransform::from_fixed(64, 0, 2_000, 2_000, 0);
        let matrix = PaintMatrix::from_transform(transform, origin);
        // 平移 1pt 后以 (50,50) 为原点放大两倍：原点映射到 (51,50)。
        assert_eq!(matrix.map_rect(Rect::new(50.0, 50.0, 0.0, 0.0)).x, 51.0);
        // 原点矩形 [40,60]² 放大后覆盖 [31,70]²。
        let mapped = matrix.map_rect(Rect::new(40.0, 40.0, 20.0, 20.0));
        assert_eq!((mapped.x, mapped.y), (31.0, 30.0));
        assert_eq!((mapped.width, mapped.height), (40.0, 40.0));
    }

    #[test]
    fn slide_sides_resolve_logical_edges_against_direction() {
        let rect = Rect::new(300.0, 0.0, 100.0, 240.0);
        assert_eq!(SlideSide::parse("start"), Some(SlideSide::Start));
        assert_eq!(SlideSide::parse("diagonal"), None);
        assert_eq!(
            SlideSide::Start.offset(rect, Direction::Ltr),
            Point::new(-100.0, 0.0)
        );
        assert_eq!(
            SlideSide::Start.offset(rect, Direction::Rtl),
            Point::new(100.0, 0.0)
        );
        assert_eq!(
            SlideSide::End.offset(rect, Direction::Ltr),
            Point::new(100.0, 0.0)
        );
        assert_eq!(
            SlideSide::End.offset(rect, Direction::Rtl),
            Point::new(-100.0, 0.0)
        );
        assert_eq!(
            SlideSide::Left.offset(rect, Direction::Rtl),
            Point::new(-100.0, 0.0),
            "physical edges do not flip"
        );
        assert_eq!(
            SlideSide::Right.offset(rect, Direction::Rtl),
            Point::new(100.0, 0.0)
        );
        assert_eq!(
            SlideSide::Top.offset(rect, Direction::Ltr),
            Point::new(0.0, -240.0)
        );
        assert_eq!(
            SlideSide::Bottom.offset(rect, Direction::Ltr),
            Point::new(0.0, 240.0)
        );
    }

    #[test]
    fn a_quarter_turn_maps_the_box_aabb() {
        let origin = Point::new(50.0, 50.0);
        let matrix = PaintMatrix::from_transform(PaintTransform::rotate(90.0), origin);
        let mapped = matrix.map_rect(Rect::new(30.0, 45.0, 40.0, 10.0));
        assert!((mapped.x - 45.0).abs() < 0.01, "{mapped:?}");
        assert!((mapped.y - 30.0).abs() < 0.01, "{mapped:?}");
        assert!((mapped.width - 10.0).abs() < 0.01, "{mapped:?}");
        assert!((mapped.height - 40.0).abs() < 0.01, "{mapped:?}");
    }
}

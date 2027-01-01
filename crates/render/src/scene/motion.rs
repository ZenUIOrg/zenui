//! renderer 拥有的动画时钟、paint 过渡与 overlay 进出场。
//!
//! 时钟由宿主推进：`SceneCache::advance` 只改变时间，场景构建读取当前时间并
//! 产出中间帧。场景报告 `is_animating`/`frame_delay`，宿主据此决定是否请求
//! 下一帧；没有活动动画时两者都表示空闲，不安排帧。
//!
//! 只有声明了 `transition-*` 的元素产生中间帧；overlay 的进出场沿用 overlay
//! 根自己的过渡声明。没有声明、时长为零或系统减少动态时直接使用最终值（高对比度仍保持动画，由系统色板驱动配色）。
//! 中间帧只改变绘制属性（颜色、不透明度、圆角、阴影与绘制变换）：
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
use zenui_style::Direction;
use zenui_style::cascade::TransitionEasing;

use crate::layout::geometry::{Point, Rect};

use super::clip_path::{ResolvedClipPath, compute_world_paint_bounds};
use super::interaction::SceneEnv;
use super::motion_engine::{MotionEngine, MotionEngineCheckpoint};
use super::motion_pass::PreLayoutMotionSummary;
use super::motion_presence::{MotionPresence, MotionPresenceCheckpoint};
use super::property_tree::{EffectGroupKey, union_non_empty};
use super::retained::RetainedLayout;
use super::style::{PaintTransition, ResolvedStyle, sample_cubic_bezier_f64};
use super::{
    ClipId, ClipShape, DisplayItem, DisplayItemKey, DisplayPayload, EffectId, EffectSpan,
    PaintChunk, Scene, TransformId,
};

pub(crate) use super::motion_transform::{CascadeTransform, PaintMatrix, SampledTransform};

/// 有活动动画时相邻两帧的最大间隔（支持高刷 240Hz 显示器与 DWM VBlank 驱动）。
pub const MOTION_FRAME_INTERVAL: Duration = Duration::from_millis(4);

/// 确定性渲染时钟。
///
/// 时钟从 0 开始，只由宿主调用 [`Ticker::advance`] 推进；场景构建读取
/// [`Ticker::now`] 计算中间帧。相同输入序列产生同一组时间与像素，测试不需要
/// 真实帧或平台计时器。宿主可用真实经过时间推进它，但时钟本身不读取系统时间。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ticker {
    now: Duration,
}

impl Ticker {
    /// 从 0 开始的时钟。
    pub const fn new() -> Self {
        Self {
            now: Duration::ZERO,
        }
    }

    /// 当前时间；从时钟创建起累计（保留完整纳秒精度，避免亚毫秒累加漂移）。
    pub const fn now(self) -> Duration {
        self.now
    }

    /// 当前时间（向下取整毫秒）。
    pub const fn now_millis(self) -> u64 {
        let ms = self.now.as_millis();
        if ms > u64::MAX as u128 {
            u64::MAX
        } else {
            ms as u64
        }
    }

    /// 当前时间（浮点毫秒，保留亚毫秒精度供连续动效引擎采样）。
    pub fn now_millis_f64(self) -> f64 {
        self.now.as_secs_f64() * 1000.0
    }

    /// 推进时钟（饱和累加完整 `Duration`，不截断亚毫秒部分）。
    pub fn advance(&mut self, delta: Duration) {
        self.now = self.now.saturating_add(delta);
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

#[derive(Clone)]
struct RetainedTransform {
    parent: u32,
    owner: Option<NodeId>,
    local: PaintMatrix,
    has_declared_transform: bool,
    is_scroll_node: bool,
    is_slide_target: bool,
}

#[derive(Clone)]
struct RetainedClip {
    parent: u32,
    transform_idx: u32,
    local_offset: Point,
    shape: ClipShape,
    is_clip_path: bool,
    owner_effect: Option<u32>,
}

#[derive(Clone)]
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
    backdrop_filter: Option<Box<super::property_tree::BackdropEffectData>>,
    mask: Option<Box<super::property_tree::MaskEffectData>>,
    isolation: bool,
    is_backdrop_root: bool,
}

#[derive(Clone)]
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
#[derive(Clone, Default)]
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
#[derive(Clone)]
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
#[derive(Clone)]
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

/// 供悬停两遍收敛在试探遍前保存、试探未收敛时回滚的事务性动效检查点。
#[derive(Clone)]
pub struct MotionCheckpoint {
    engine: MotionEngineCheckpoint,
    presence: MotionPresenceCheckpoint,
    retention: HashMap<NodeId, OverlayRetention>,
    entering: HashMap<NodeId, OverlayAnimation>,
    exits: Vec<OverlayExit>,
    current_roots: Vec<NodeId>,
    seen_build: bool,
    entered: Vec<NodeId>,
    exited: Vec<NodeId>,
}

/// 每棵树的统一动画状态：时钟、计算值动效引擎、Presence 与旧 overlay 生命周期。
///
/// 状态随 `SceneCache` 与窗口树同生共死；节点消失后轨迹在下一次构建被清理。
pub(super) struct Motion {
    ticker: Ticker,
    pub(super) engine: MotionEngine,
    pub(super) presence: MotionPresence,
    retention: HashMap<NodeId, OverlayRetention>,
    entering: HashMap<NodeId, OverlayAnimation>,
    exits: Vec<OverlayExit>,
    /// 本帧每个带 `slide-from` 的元素在最终几何上的出场偏移。
    ///
    /// 发射时记录，`retain` 用祖先链把偏移展开到每条绘制记录，退出阶段
    /// 因此不需要重新读取快照或布局。
    slide_offsets: HashMap<NodeId, Point>,
    /// 本帧打开的旧式 intrinsic overlay 根；保持发射顺序，退出与保留顺序因此
    /// 与 z/逻辑顺序一致且跨运行确定。
    current_roots: Vec<NodeId>,
    seen_build: bool,
    /// 本帧完成进入阶段的旧式 overlay 根。
    entered: Vec<NodeId>,
    /// 本帧完成退出阶段的旧式 overlay 根。
    exited: Vec<NodeId>,
}

impl Motion {
    pub(super) fn new() -> Self {
        Self {
            ticker: Ticker::new(),
            engine: MotionEngine::new(),
            presence: MotionPresence::new(),
            retention: HashMap::new(),
            entering: HashMap::new(),
            exits: Vec::new(),
            slide_offsets: HashMap::new(),
            current_roots: Vec::new(),
            seen_build: false,
            entered: Vec::new(),
            exited: Vec::new(),
        }
    }

    pub(super) fn checkpoint(&self) -> MotionCheckpoint {
        MotionCheckpoint {
            engine: self.engine.checkpoint(),
            presence: self.presence.checkpoint(),
            retention: self.retention.clone(),
            entering: self.entering.clone(),
            exits: self.exits.clone(),
            current_roots: self.current_roots.clone(),
            seen_build: self.seen_build,
            entered: self.entered.clone(),
            exited: self.exited.clone(),
        }
    }

    pub(super) fn restore(&mut self, cp: MotionCheckpoint) {
        self.engine.restore(cp.engine);
        self.presence.restore(cp.presence);
        self.retention = cp.retention;
        self.entering = cp.entering;
        self.exits = cp.exits;
        self.current_roots = cp.current_roots;
        self.seen_build = cp.seen_build;
        self.entered = cp.entered;
        self.exited = cp.exited;
        self.slide_offsets.clear();
    }

    pub(super) const fn ticker(&self) -> Ticker {
        self.ticker
    }

    pub(super) fn advance(&mut self, delta: Duration) {
        self.ticker.advance(delta);
    }

    pub(super) fn presence_is_empty(&self) -> bool {
        self.presence.is_empty()
    }

    pub(super) fn has_legacy_overlay_activity(&self) -> bool {
        !self.entering.is_empty()
            || !self.exits.is_empty()
            || !self.current_roots.is_empty()
            || !self.retention.is_empty()
            || !self.entered.is_empty()
            || !self.exited.is_empty()
    }

    /// 丢弃 overlay / Presence 进入/退出记录与保留帧。
    ///
    /// 窗口隐藏或最终关闭后不会再有动画帧唤醒：继续保留退出记录会让重新
    /// 显示的第一帧画出已经逻辑关闭的子树，保留的进入状态也会从旧进度继续。
    /// 下一次构建按首次构建处理，直接呈现最终状态。
    pub(super) fn clear_overlay_lifecycle(&mut self) {
        self.engine.clear_all();
        self.presence.clear_all();
        self.entering.clear();
        self.exits.clear();
        self.retention.clear();
        self.current_roots.clear();
        self.slide_offsets.clear();
        self.entered.clear();
        self.exited.clear();
        self.seen_build = false;
    }

    /// 开始一次构建：根据上一帧的旧式 open overlay 根决定进入/退出
    /// （已声明 S06 Presence 入场/退场样式的 overlay 根由 `MotionPresence` 托管，避免双重缩淡）。
    pub(super) fn begin(
        &mut self,
        env: &SceneEnv,
        roots: &[(NodeId, TaffyNodeId)],
        layout: &RetainedLayout,
    ) {
        let now = self.ticker.now_millis();
        let enabled = animations_allowed(env);
        // 发射阶段重新记录；退出保留只读本帧的偏移。
        self.slide_offsets.clear();
        self.entered.clear();
        self.exited.clear();
        let legacy_roots: Vec<(NodeId, TaffyNodeId)> = roots
            .iter()
            .copied()
            .filter(|&(_, tnode)| {
                let uses_s06_presence = layout.meta.get(&tnode).is_some_and(|m| {
                    m.snapshot_key.is_some_and(|k| {
                        layout.cascade.has_enter_presence(k) || layout.cascade.has_exit_presence(k)
                    })
                });
                !uses_s06_presence
            })
            .collect();
        let current: Vec<NodeId> = legacy_roots.iter().map(|(id, _)| *id).collect();
        let previous = std::mem::replace(&mut self.current_roots, current.clone());
        if !enabled {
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
            for (root, node) in &legacy_roots {
                if !previous.contains(root) {
                    self.exits.retain(|exit| exit.root != *root);
                    let transition = layout
                        .meta
                        .get(node)
                        .and_then(|meta| meta.target_resolved.or(meta.resolved))
                        .and_then(ResolvedStyle::transition);
                    if let Some(transition) = transition
                        && transition.duration_millis() > 0
                        && !self.entering.contains_key(root)
                    {
                        self.entering
                            .insert(*root, OverlayAnimation::from_transition(now, transition));
                    } else {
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
            self.entered.extend(self.current_roots.iter().copied());
        }
        self.seen_build = true;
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
            let pt = Arc::make_mut(&mut scene.property_trees);
            pt.effects.finalize(&pt.transforms);
            let spans = Arc::make_mut(&mut scene.display_list.effect_spans);
            if let Some(root_span) = spans.first_mut() {
                root_span.item_end = scene.display_list.items.len() as u32;
                root_span.chunk_end = scene.display_list.chunks.len() as u32;
            }
            for span in spans.iter_mut() {
                span.world_bounds = pt.effects.get(span.effect_id).subtree_world_bounds;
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

    /// 结束一次构建：汇总统一动效引擎、Presence 与旧式 overlay 的完成报告和下一帧延迟。
    pub(super) fn finish(
        &mut self,
        scene: &mut Scene,
        pre_summary: PreLayoutMotionSummary,
        presence_exiting: Vec<NodeId>,
        presence_deadline_ms: Option<f64>,
    ) {
        let now = self.ticker.now_millis();
        let mut keep_keys = HashSet::new();
        self.presence.collect_ghost_motion_keys(&mut keep_keys);
        if pre_summary.incremental && keep_keys.is_empty() {
            self.engine.finish_frame_incremental();
        } else {
            self.engine.finish_frame(&keep_keys);
        }

        let mut deadline: Option<u64> = None;
        if let Some(d) = pre_summary.finite_deadline_ms {
            let end = d.ceil().max(now as f64) as u64;
            if end > now {
                deadline = Some(deadline.map_or(end, |cur| cur.max(end)));
            }
        }
        if let Some(d) = presence_deadline_ms {
            let end = d.ceil().max(now as f64) as u64;
            if end > now {
                deadline = Some(deadline.map_or(end, |cur| cur.max(end)));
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
        for id in presence_exiting {
            if !exiting.contains(&id) {
                exiting.push(id);
            }
        }

        let mut entered = std::mem::take(&mut self.entered);
        for id in self.presence.take_entered() {
            if !entered.contains(&id) {
                entered.push(id);
            }
        }
        let mut exited = std::mem::take(&mut self.exited);
        for id in self.presence.take_exited() {
            if !exited.contains(&id) {
                exited.push(id);
            }
        }

        scene.exiting_overlay_roots = exiting;
        scene.entered_overlay_roots = entered;
        scene.exited_overlay_roots = exited;
        scene.animating = deadline.is_some()
            || pre_summary.has_running_finite
            || pre_summary.has_running_infinite;
        scene.frame_delay = deadline.map(|end| {
            let remaining = Duration::from_millis(end.saturating_sub(now));
            remaining.min(MOTION_FRAME_INTERVAL)
        });
        if pre_summary.has_running_infinite
            || (pre_summary.has_running_finite && scene.frame_delay.is_none())
        {
            scene.animating = true;
            scene.frame_delay = Some(scene.frame_delay.map_or(MOTION_FRAME_INTERVAL, |delay| {
                delay.min(MOTION_FRAME_INTERVAL)
            }));
        }
        let base_unoffloadable = deadline.is_some()
            || pre_summary.has_running_finite
            || pre_summary.has_unoffloadable_infinite
            || !scene.exiting_overlay_roots.is_empty();
        scene.compositor_plan = super::compositor::build_compositor_plan(
            scene,
            &pre_summary.compositor_spins,
            base_unoffloadable,
        );
    }
}

impl super::SceneCache {
    /// 获取当前动效与 Presence 状态机的事务性检查点，供悬停两遍收敛在试探遍失败后回滚。
    pub fn motion_checkpoint(&self) -> MotionCheckpoint {
        self.motion.checkpoint()
    }

    /// 恢复此前经 [`super::SceneCache::motion_checkpoint`] 保存的动效与 Presence 状态机检查点。
    pub fn restore_motion_checkpoint(&mut self, checkpoint: MotionCheckpoint) {
        self.motion.restore(checkpoint);
        self.emit_baseline = None;
    }
}

/// 将退出幽灵微场景的完整展示列表与属性树以 `inert` 独立效果组嫁接到主场景末尾。
#[cfg_attr(not(feature = "motion"), allow(dead_code))]
pub(super) fn graft_mini_scene_as_exit(
    scene: &mut Scene,
    root: NodeId,
    mini: &Scene,
    shift: PaintMatrix,
) {
    let empty_slides = HashMap::new();
    let subtree = extract_overlay_subtree(mini, root, &empty_slides);
    if subtree.items.is_empty() {
        return;
    }
    graft_exit_subtree(scene, root, &subtree, shift, 1.0, 0.0);
    let pt = Arc::make_mut(&mut scene.property_trees);
    pt.effects.finalize(&pt.transforms);
    let spans = Arc::make_mut(&mut scene.display_list.effect_spans);
    if let Some(root_span) = spans.first_mut() {
        root_span.item_end = scene.display_list.items.len() as u32;
        root_span.chunk_end = scene.display_list.chunks.len() as u32;
    }
    for span in spans.iter_mut() {
        span.world_bounds = pt.effects.get(span.effect_id).subtree_world_bounds;
    }
}

/// 系统偏好是否允许动画：仅由 `prefers-reduced-motion` 控制；高对比度与动效正交。
fn animations_allowed(env: &SceneEnv) -> bool {
    !env.reduced_motion()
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
            backdrop_filter: node.backdrop_filter.clone(),
            mask: node.mask.clone(),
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
    let pt = Arc::make_mut(&mut scene.property_trees);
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
    let exit_eid = pt.effects.push_spec(
        &pt.transforms,
        EffectId::ROOT,
        super::property_tree::EffectNodeSpec {
            group_key: EffectGroupKey::ExitOverlay(root),
            transform_id: exit_tid,
            local_offset: Point::ZERO,
            clip_id: ClipId::ROOT,
            opacity: exit_opacity,
            clip_path: None,
            mix_blend_mode: zenui_style::cascade::BlendModeVal::Normal,
            filter_ops: None,
            backdrop_filter: None,
            mask: None,
            isolation: true,
            is_backdrop_root: exit_opacity < 1.0,
        },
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
        let id = pt.effects.push_spec(
            &pt.transforms,
            parent,
            super::property_tree::EffectNodeSpec {
                group_key: e.group_key,
                transform_id: tid,
                local_offset: e.local_offset,
                clip_id: ClipId::ROOT,
                opacity: e.opacity,
                clip_path: e.clip_path.clone(),
                mix_blend_mode: e.mix_blend_mode,
                filter_ops: e.filter_ops.clone(),
                backdrop_filter: e.backdrop_filter.clone(),
                mask: e.mask.clone(),
                isolation: e.isolation,
                is_backdrop_root: e.is_backdrop_root,
            },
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
    let spans = Arc::make_mut(&mut dl.effect_spans);
    let chunks = Arc::make_mut(&mut dl.chunks);
    let exit_span_idx = spans.len() as u32;
    let start_item = dl.items.len() as u32;
    let start_chunk = chunks.len() as u32;
    spans.push(EffectSpan {
        effect_id: exit_eid,
        parent_span: (!spans.is_empty()).then_some(0),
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
            let span = &mut spans[closed as usize];
            span.item_end = dl.items.len() as u32;
            span.chunk_end = chunks.len() as u32;
            force_new_chunk = true;
        }
        for &eid in &chain_buf[lcp..] {
            let parent_span = active_spans.last().map(|&(_, s)| s);
            let si = spans.len() as u32;
            spans.push(EffectSpan {
                effect_id: eid,
                parent_span,
                item_start: dl.items.len() as u32,
                item_end: dl.items.len() as u32,
                chunk_start: chunks.len() as u32,
                chunk_end: chunks.len() as u32,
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
            .map_or(0, |&(_, s)| spans[s as usize].chunk_start);
        let can_extend = !force_new_chunk
            && (chunks.len() as u32) > cur_span_chunk_start
            && chunks
                .last()
                .is_some_and(|c| c.effect_id == mapped_eid && c.item_end == item_idx);
        force_new_chunk = false;
        if can_extend {
            let chunk = chunks.last_mut().expect("chunk exists");
            chunk.item_end = item_idx + 1;
            chunk.world_bounds = union_non_empty(chunk.world_bounds, world_paint_bounds);
        } else {
            chunks.push(PaintChunk {
                effect_id: mapped_eid,
                item_start: item_idx,
                item_end: item_idx + 1,
                world_bounds: world_paint_bounds,
            });
        }
    }

    while let Some((_, closed)) = active_spans.pop() {
        let span = &mut spans[closed as usize];
        span.item_end = dl.items.len() as u32;
        span.chunk_end = chunks.len() as u32;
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

//! 平台无关的硬件合成器动效离载规划器（`#![forbid(unsafe_code)]`）。
//!
//! 将满足严格视觉等价契约的无限匀速旋转纯矢量图标（如 `animate-spin`）抽象为
//! [`CompositorOffloadLayer`] 描述，供原生平台合成器（Windows DirectComposition）在零 CPU
//! 唤醒下以显示器原生刷新率独立旋转：
//!
//! 1. **线性旋转时间线识别**：仅在编译关键帧时间线时判定一次，确认属性仅触及纯 2D 旋转、
//!    所有停点无非匀速缓动覆写且全停点及区间中点严格线性、单周期净转角为 `±360°`（支持无限周期无缝衔接）；
//! 2. **零遮挡与裁剪可表达性**：以旋转枢轴为圆心构造保守扫掠包围盒 `sweep_bounds_world`，
//!    经 `SpatialGrid` 校验无任何后续非空展示项覆盖其上方，并提取可由硬件表达的祖先矩形/圆角裁剪链；
//! 3. **单一隔离不透明度组精确代数恒等式（8 位量化误差 ≤ 1 LSB）**：当旋转图标位于单一 `0 < α < 1` 隔离不透明度组
//!    （如 `aria-disabled:opacity-50` 的 pending 按钮）内且该组下方在 `sweep_bounds_world` 内为
//!    单一均匀不透明纯色底衬 `P` 时，主交换链省略该图标并由合成器以有效颜色
//!    `C_eff = round(α·S_rgb + (1 - α)·P)`、原 alpha `S_a` 执行 `SrcOver`，对任意按钮内部背景 `B`
//!    与任意抗锯齿覆盖率 `S_a ∈ [0, 1]` 在实数域与 CSS Compositing Level 1 隔离组合成严格等价（经 8 位通道量化误差 ≤ 1 LSB）；
//! 4. **全量场景保真**：`Scene::display_list` 始终保持完整，命中测试、UIA 与离屏读回零改变；
//!    仅当宿主实际兑现部分或全部图层时，通过 `PaintCache::prepare_with_omissions` 省略对应主交换链项。

use std::sync::{Arc, OnceLock};

use zenui_presentation::NodeId;
#[cfg(feature = "motion")]
use zenui_style::cascade::animate::{
    CompiledKeyframeTimeline, all_animatable_standard_props, evaluate_keyframe_timeline_layer,
};
#[cfg(feature = "motion")]
use zenui_style::cascade::motion_ir::{
    AnimationDirectionVal, AnimationFillModeVal, AnimationIterationCountVal, AnimationPlayStateVal,
    EasingFunction, MotionFloat, ResolvedAnimationLayer,
};
use zenui_style::cascade::{BlendModeVal, FixedPercent, LengthPercentage, TransformBoxVal};
#[cfg(feature = "motion")]
use zenui_style::cascade::{ComputedStyle, StandardProperty, Transform2dOp};

use crate::icon::IconElement;
use crate::icon::compositor_raster::{
    IconPaintPlan, ResolvedIconDrawOp, can_rasterize_compositor_icon, resolve_icon_layers_and_ops,
};
use crate::icon::decode::should_auto_mirror_icon;
use crate::layout::geometry::{Point, Rect};
use crate::paint::{CornerRadii, effective_border_widths};
use crate::palette::{RenderPalette, resolve_color};

use super::incremental::effective_paint_bounds;
use super::paint_record::{DisplayItem, DisplayPayload, ElementPart, PaintElement};
use super::paint_visuals::{compute_transform_origin, transform_reference_box_with_insets};
use super::property_tree::{ClipId, ClipShape, EffectId, PropertyTrees};
use super::{Scene, intersect_rect};

/// 单个合成器离载精灵允许的最大内容物理边长（像素）；超限退回主渲染路径。
pub const MAX_COMPOSITOR_SPRITE_DIM: u16 = 128;
/// 单窗口同时允许离载的硬件合成图层预算上限。
pub const MAX_COMPOSITOR_LAYERS: usize = 32;

/// 平台无关的合成器离载动画稳定标识（对应存活元素 `NodeId`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CompositorAnimationId(pub NodeId);

/// 硬件合成器可原生执行的周期动画曲线。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CompositorAnimation {
    /// 线性无限匀速旋转：`angle(t) = start_deg + deg_per_sec * t`，每 `period_sec` 周期无漂移重复。
    LinearInfiniteRotate {
        /// 采样时刻 `sample_time_ms` 对应的旋转角度（度，顺时针，y 向下）。
        start_deg: f32,
        /// 恒定角速度（度/秒，正向为正、反向为负）。
        deg_per_sec: f32,
        /// 单周期时长（秒，`> 0.0`）。
        period_sec: f64,
    },
}

/// 可由硬件合成器原生表达的祖先世界空间矩形/圆角裁剪。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompositorClip {
    /// 世界逻辑像素矩形。
    pub rect_world: Rect,
    /// 四角均匀圆角半径 `[tl, tr, br, bl]`（逻辑像素；全零表示纯轴对齐矩形）。
    pub radii: [f32; 4],
}

/// 合成器隔离不透明度组恒等式所使用的底衬来源分类（供透明窗口拒绝依赖根清屏色的离载）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TintBackdrop {
    /// 无祖先不透明度组（直接以图标自身颜色合成）。
    None,
    /// 扫掠区域完全被不透明绘制元素覆盖（安全，即使透明窗口也可精确离载）。
    OpaqueElement([u8; 4]),
    /// 扫掠区域穿透至窗口根清屏色（透明/Mica/Acrylic 窗口须拒绝此项离载）。
    RootPalette([u8; 4]),
}

/// 静态 0° 合成器离载精灵描述（Lane 1 单色与 Lane 2 多色/双色调/半透明与 `SdfMaskAtlas` 单源共享）。
#[derive(Clone, Debug, PartialEq)]
pub struct CompositorSpriteSpec {
    /// 图标几何与字形载荷（本地未旋转坐标系）。
    pub icon: IconElement,
    /// 经单源 `resolve_icon_layers_and_ops` 解析的有序绘制操作。
    pub(crate) ops: Arc<[ResolvedIconDrawOp]>,
    /// Lane 1 单色离载有效直通 sRGB 颜色（含隔离不透明度组恒等式）；Lane 2 多色/双色调/半透明为 `None`。
    pub mono_effective_tint_srgb: Option<[u8; 4]>,
    /// 隔离不透明度组底衬来源与不透明色（`TintBackdrop::None` 表示无祖先不透明度组）。
    pub tint_backdrop: TintBackdrop,
    /// 隔离不透明度组不透明度（无组时为 `1.0`）。
    pub group_alpha: f32,
    /// 是否应用单源 RTL 自动镜像（直接烘焙进 0° 精灵位图）。
    pub auto_mirror: bool,
    /// 构建本场景时的窗口 DPI 缩放比。
    pub dpi_scale: f32,
}

/// 经 `rasterize_compositor_icon_bgra` 光栅化后的静态预乘 `BGRA8` 精灵瓦片（含四周 1px 透明保护环）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterizedCompositorSprite {
    /// 图标内容物理宽（像素，不含保护环）。
    pub width: u16,
    /// 图标内容物理高（像素，不含保护环）。
    pub height: u16,
    /// 内容左上角相对 `icon_origin_world * dpi_scale` 的整数物理偏移 X。
    pub bearing_x: i16,
    /// 内容左上角相对 `icon_origin_world * dpi_scale` 的整数物理偏移 Y。
    pub bearing_y: i16,
    /// 含四周 1px 透明保护环的预乘 BGRA8 像素缓冲，尺寸 `(width + 2) * (height + 2) * 4`。
    pub premul_bgra: Vec<u8>,
}

/// 单条可交由原生硬件合成器独立驱动的离载动画图层描述。
#[derive(Clone, Debug, PartialEq)]
pub struct CompositorOffloadLayer {
    /// 稳定身份标识，供宿主跨帧复用视觉与动画对象。
    pub id: CompositorAnimationId,
    /// 对应 `DisplayList` 的展示项下标（宿主兑现后在主交换链中省略该项）。
    pub item_index: u32,
    /// 图标 24×24 设计盒左上角在世界逻辑坐标中的未旋转位置（与 `emit_icon_sprite` 同源）。
    pub icon_origin_world: Point,
    /// 旋转枢轴在世界逻辑坐标中的位置（已解析的 `transform-origin`）。
    pub pivot_world: Point,
    /// 旋转全角度保守外接包围盒（世界逻辑像素）。
    pub sweep_bounds_world: Rect,
    /// 窗口 DPI 缩放比。
    pub dpi_scale: f32,
    /// 静态 0° 精灵描述。
    pub sprite: CompositorSpriteSpec,
    /// 从外到内的祖先裁剪链（纯矩形已折叠，圆角裁剪完整保留）。
    pub clip_chain: Arc<[CompositorClip]>,
    /// 硬件动画曲线参数。
    pub animation: CompositorAnimation,
    /// 本动画扣除初始延迟后的稳定起算时刻（毫秒，用于跨滚动/缩放免重建动画）。
    pub epoch_start_ms: f64,
    /// `start_deg` 对应的 `SceneCache::ticker` 采样时刻（毫秒）。
    pub sample_time_ms: f64,
}

/// 本帧场景的硬件合成器离载计划。
#[derive(Clone, Debug, PartialEq)]
pub struct CompositorMotionPlan {
    layers: Arc<[CompositorOffloadLayer]>,
    offscreen_covered: Arc<[CompositorAnimationId]>,
    has_unoffloadable_cpu_animation: bool,
}

fn empty_layers_arc() -> Arc<[CompositorOffloadLayer]> {
    static EMPTY: OnceLock<Arc<[CompositorOffloadLayer]>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from([] as [CompositorOffloadLayer; 0])))
}

fn empty_ids_arc() -> Arc<[CompositorAnimationId]> {
    static EMPTY: OnceLock<Arc<[CompositorAnimationId]>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from([] as [CompositorAnimationId; 0])))
}

impl Default for CompositorMotionPlan {
    fn default() -> Self {
        Self::idle(false)
    }
}

impl CompositorMotionPlan {
    /// 无离载候选图层时的零分配构造。
    pub(crate) fn idle(has_unoffloadable_cpu_animation: bool) -> Self {
        Self {
            layers: empty_layers_arc(),
            offscreen_covered: empty_ids_arc(),
            has_unoffloadable_cpu_animation,
        }
    }

    /// 可交由硬件合成器驱动的可见图层（按 `DisplayList` 绘制顺序升序排列）。
    pub fn layers(&self) -> &[CompositorOffloadLayer] {
        &self.layers
    }

    /// 已完全滚出视口或透明不可见的合格旋转节点（无需建立合成图层，也不必唤醒 CPU）。
    pub fn offscreen_covered(&self) -> &[CompositorAnimationId] {
        &self.offscreen_covered
    }

    /// 是否存在无法离载、仍必须由 CPU 定时驱动的活跃动画（有限过渡/关键帧、overlay 进出场或不合格无限动画）。
    pub const fn has_unoffloadable_cpu_animation(&self) -> bool {
        self.has_unoffloadable_cpu_animation
    }

    /// 当宿主已兑现 `realized` 列表中的图层时，是否覆盖了本帧全部活动动画（可停表休眠）。
    pub fn covers_all_animations(&self, realized: &[CompositorAnimationId]) -> bool {
        if self.has_unoffloadable_cpu_animation {
            return false;
        }
        self.layers.iter().all(|layer| realized.contains(&layer.id))
    }
}

/// 动效引擎为单个合格的线性无限旋转节点产出的时间线事实（仅在编译/评估阶段传递）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CompositorSpinFact {
    pub(super) node_id: NodeId,
    pub(super) epoch_start_ms: f64,
    pub(super) sample_time_ms: f64,
    pub(super) start_deg: f32,
    pub(super) deg_per_sec: f32,
    pub(super) period_sec: f64,
}

/// 编译期一次性识别关键帧时间线是否为纯线性 `±360°` 单轴旋转；
/// 逐停点校验 `timing_override` 仅允许 `None` 或 `LINEAR`，并在所有停点及相邻区间中点
/// 验证旋转角严格落在 `a0 + delta * p`（`|delta| == 360°`）且无非旋转变换，杜绝 `steps(...)`
/// 或中间停点混叠误判。返回 `Some((start_deg_at_0, delta_deg))`，其余返回 `None`。
#[cfg(feature = "motion")]
pub(super) fn classify_linear_spin_timeline(
    timeline: &CompiledKeyframeTimeline,
    base: &ComputedStyle,
) -> Option<(f32, f32)> {
    if !timeline.animated_custom.is_empty()
        || timeline.animated_standard.is_empty()
        || timeline.stops.is_empty()
    {
        return None;
    }
    for &prop in all_animatable_standard_props() {
        if timeline.animated_standard.contains(prop)
            && !matches!(prop, StandardProperty::Transform | StandardProperty::Rotate)
        {
            return None;
        }
    }
    // 要求基础样式不含静态非零平移或缩放，保证采样结果可纯粹归约为绕固定枢轴旋转。
    if let Some(eff) = base.effects.as_deref()
        && (eff.translate.is_some() || eff.scale.is_some())
    {
        return None;
    }
    // 禁止任何停点声明非匀速段级缓动（如 `steps(4/8/12, end)` / `ease-in-out`）。
    for stop in &timeline.stops {
        if let Some(easing) = stop.timing_override.as_ref()
            && *easing != EasingFunction::LINEAR
        {
            return None;
        }
    }

    // 构造覆盖全部停点与每段区间中点的完备探测集（停点段内均已证明为线性缓动，故端点+中点构成充要判定）。
    let mut offsets: Vec<f64> = Vec::with_capacity(timeline.stops.len() * 2 + 4);
    offsets.push(0.0);
    offsets.push(1.0);
    for stop in &timeline.stops {
        offsets.push(stop.offset().clamp(0.0, 1.0));
    }
    crate::sort_util::sort_f64s(&mut offsets);
    offsets.dedup_by(|a, b| (*a - *b).abs() <= 1e-7);

    let mut probes: Vec<f64> = Vec::with_capacity(offsets.len() * 2);
    for w in offsets.windows(2) {
        probes.push(w[0]);
        probes.push(0.5 * (w[0] + w[1]));
    }
    probes.push(*offsets.last()?);

    const PROBE_DURATION_MS: i32 = 1_000_000;
    let probe_layer = ResolvedAnimationLayer {
        name: Arc::from("spin-probe"),
        duration_ms: PROBE_DURATION_MS,
        delay_ms: 0,
        easing: EasingFunction::LINEAR,
        iteration_count: AnimationIterationCountVal::Finite(MotionFloat::from_f64(1.0)),
        direction: AnimationDirectionVal::Normal,
        fill_mode: AnimationFillModeVal::Forwards,
        play_state: AnimationPlayStateVal::Running,
    };

    let eval_at = |p: f64| -> Option<f64> {
        let mut out = base.clone();
        evaluate_keyframe_timeline_layer(
            timeline,
            base,
            &probe_layer,
            p * f64::from(PROBE_DURATION_MS),
            &mut out,
        );
        extract_pure_rotation_deg(&out)
    };

    let a0 = eval_at(0.0)?;
    let a1 = eval_at(1.0)?;
    let delta = a1 - a0;
    if (delta.abs() - 360.0).abs() > 1e-2 {
        return None;
    }
    for &p in &probes {
        let actual = eval_at(p)?;
        let expected = a0 + delta * p;
        if (actual - expected).abs() > 1e-2 {
            return None;
        }
    }
    Some((a0 as f32, delta as f32))
}

#[cfg(feature = "motion")]
fn extract_pure_rotation_deg(style: &ComputedStyle) -> Option<f64> {
    let Some(eff) = style.effects.as_deref() else {
        return Some(0.0);
    };
    if eff.translate.is_some() || eff.scale.is_some() {
        return None;
    }
    let mut angle = 0.0_f64;
    if let Some(rot) = eff.rotate {
        angle += rot.to_f64_deg();
    }
    if let Some(ops) = eff.transform_ops.as_deref() {
        for &op in ops.iter() {
            match op {
                Transform2dOp::Rotate(deg) => angle += deg.to_f64_deg(),
                _ => return None,
            }
        }
    }
    angle.is_finite().then_some(angle)
}

/// 在全量或增量发射完成后，基于最终属性树、展示列表与空间网格构建 [`CompositorMotionPlan`]。
pub(super) fn build_compositor_plan(
    scene: &Scene,
    spins: &[CompositorSpinFact],
    base_unoffloadable: bool,
) -> CompositorMotionPlan {
    if spins.is_empty() {
        return CompositorMotionPlan::idle(base_unoffloadable);
    }
    let dpi_scale = scene.viewport.scale();
    if !(dpi_scale.is_finite() && dpi_scale > 0.0) {
        return CompositorMotionPlan::idle(true);
    }

    let mut has_unoffloadable = base_unoffloadable;
    let mut layers = Vec::with_capacity(spins.len().min(MAX_COMPOSITOR_LAYERS));
    let mut offscreen_covered = Vec::new();
    let mut candidates = Vec::new();
    let mut bg_candidates = Vec::new();

    for &spin in spins {
        match evaluate_spin_candidate(scene, spin, dpi_scale, &mut candidates, &mut bg_candidates) {
            CandidateResult::Layer(layer) => {
                if layers.len() < MAX_COMPOSITOR_LAYERS {
                    layers.push(layer);
                } else {
                    has_unoffloadable = true;
                }
            }
            CandidateResult::OffscreenCovered(id) => offscreen_covered.push(id),
            CandidateResult::Reject => has_unoffloadable = true,
        }
    }

    crate::sort_util::sort_by_u64_key(&mut layers, |l| u64::from(l.item_index));

    // 独立性约束：若两个已接受离载图层的保守扫掠盒相交，仅保留绘制顺序在后的图层并退回在前的图层
    // 至 CPU 主路径，避免单一图层退化或隔离不透明度底衬假设被早绘旋转图层破坏。
    if layers.len() > 1 {
        let mut keep = vec![true; layers.len()];
        for i in 0..layers.len() {
            for j in (i + 1)..layers.len() {
                let inter =
                    intersect_rect(layers[i].sweep_bounds_world, layers[j].sweep_bounds_world);
                if inter.width > 0.0 && inter.height > 0.0 {
                    keep[i] = false;
                    has_unoffloadable = true;
                    break;
                }
            }
        }
        let mut idx = 0_usize;
        layers.retain(|_| {
            let k = keep[idx];
            idx += 1;
            k
        });
    }

    CompositorMotionPlan {
        layers: if layers.is_empty() {
            empty_layers_arc()
        } else {
            Arc::from(layers)
        },
        offscreen_covered: if offscreen_covered.is_empty() {
            empty_ids_arc()
        } else {
            Arc::from(offscreen_covered)
        },
        has_unoffloadable_cpu_animation: has_unoffloadable,
    }
}

enum CandidateResult {
    Layer(CompositorOffloadLayer),
    OffscreenCovered(CompositorAnimationId),
    Reject,
}

fn evaluate_spin_candidate(
    scene: &Scene,
    spin: CompositorSpinFact,
    dpi_scale: f32,
    candidates: &mut Vec<u32>,
    bg_candidates: &mut Vec<u32>,
) -> CandidateResult {
    let pt = &scene.property_trees;
    let dl = &scene.display_list;
    let id = CompositorAnimationId(spin.node_id);

    // 1. 节点必须存在且为严格叶节点（无子元素、无生成伪元素）。
    let Some(scene_el) = scene.node(spin.node_id) else {
        return CandidateResult::Reject;
    };
    if scene_el.visual() != super::Visual::Icon || scene_el.icon().is_none() {
        return CandidateResult::Reject;
    }
    if scene
        .elements
        .iter()
        .any(|e| e.parent() == Some(spin.node_id))
        || scene
            .pseudo_elements
            .iter()
            .any(|p| p.owner() == spin.node_id)
    {
        return CandidateResult::Reject;
    }

    // 2. 在活跃展示列表中定位唯一条目；若因离屏裁剪未入展示列表，确认扫掠范围确与裁剪/视口无交。
    let mut matched_idx: Option<u32> = None;
    for idx in 0..scene.live_display_item_count {
        let item = &dl.items[idx];
        if item.owner_id == Some(spin.node_id) {
            if matched_idx.is_some() {
                return CandidateResult::Reject;
            }
            matched_idx = Some(idx as u32);
        }
    }
    let Some(item_idx) = matched_idx else {
        if pt.effects.is_effectively_invisible(scene_el.effect_id) {
            return CandidateResult::OffscreenCovered(id);
        }
        // 若存在祖先滤镜外扩（如 `drop-shadow` 可把裁剪/离屏内容投影进视口）或本元素自带阴影/外轮廓/滤镜，
        // 绝不归类为 `OffscreenCovered`，以免旋转后外扩墨迹进入视口却被误冻眠。
        let fx = scene_el.computed.effects.as_deref();
        let has_ink_bleed = pt.effects.has_ancestor_filter_outset(scene_el.effect_id)
            || scene_el.resolved.shadow().is_some()
            || (scene_el.resolved.outline_width() > 0.0
                && !matches!(
                    scene_el.computed.paint.outline_style,
                    zenui_style::cascade::BorderStyleVal::None
                ))
            || scene_el
                .computed
                .paint
                .box_shadow
                .as_deref()
                .is_some_and(|s| !s.is_empty())
            || fx
                .and_then(|e| e.filter_ops.as_deref())
                .is_some_and(|f| !f.is_empty());
        if has_ink_bleed {
            return CandidateResult::Reject;
        }
        let clip_node = pt.clips.get(scene_el.clip_id);
        if clip_node.is_empty {
            return CandidateResult::OffscreenCovered(id);
        }
        let vp = Rect::new(0.0, 0.0, scene.viewport.width(), scene.viewport.height());
        let vis_clip = intersect_rect(clip_node.world_aabb, vp);
        if vis_clip.width <= 0.0 || vis_clip.height <= 0.0 {
            return CandidateResult::OffscreenCovered(id);
        }
        // 按真实世界变换矩阵、`transform-box` 与 `transform-origin` 计算全角度保守扫掠盒，
        // 避免带祖先平移或偏心 `transform-origin` 的离屏节点在旋转进入视口时被错误冻眠。
        let world = scene_el.world_transform_matrix();
        let [a, b, c, d, tx, ty] = world.components();
        let (sin_e, cos_e) = spin.start_deg.to_radians().sin_cos();
        if !(a.is_finite()
            && b.is_finite()
            && c.is_finite()
            && d.is_finite()
            && tx.is_finite()
            && ty.is_finite())
            || (a - cos_e).abs() > 1e-3
            || (b - sin_e).abs() > 1e-3
            || (c + sin_e).abs() > 1e-3
            || (d - cos_e).abs() > 1e-3
        {
            return CandidateResult::Reject;
        }
        let el_rect = scene_el.rect();
        let content_rect = scene_el.css_content_rect;
        let ref_box = match fx.map_or(TransformBoxVal::ViewBox, |e| e.transform_box) {
            TransformBoxVal::ContentBox | TransformBoxVal::FillBox => Rect::new(
                content_rect.x - el_rect.x,
                content_rect.y - el_rect.y,
                content_rect.width,
                content_rect.height,
            ),
            TransformBoxVal::BorderBox | TransformBoxVal::StrokeBox | TransformBoxVal::ViewBox => {
                Rect::new(0.0, 0.0, el_rect.width, el_rect.height)
            }
        };
        let half = LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0));
        let (ox, oy) = fx.and_then(|e| e.transform_origin).unwrap_or((half, half));
        let local_origin = Point::new(
            ref_box.x + ox.resolve_px(ref_box.width),
            ref_box.y + oy.resolve_px(ref_box.height),
        );
        let pivot_world = world.map_point(local_origin);
        let unrotated_origin = Point::new(
            pivot_world.x - local_origin.x,
            pivot_world.y - local_origin.y,
        );
        let mut sweep_src = Rect::new(
            unrotated_origin.x,
            unrotated_origin.y,
            el_rect.width,
            el_rect.height,
        );
        if let Some(icon) = scene_el.icon() {
            // `SceneElement::icon` 的矩形位于场景布局坐标系（已叠加 `el_rect.x/y`），
            // 须先扣回元素本地坐标再叠到 `unrotated_origin` 上，避免重复加偏移量。
            let ir = icon.rect();
            let local_icon_x = ir.x - el_rect.x;
            let local_icon_y = ir.y - el_rect.y;
            let hs = icon.stroke_pad_logical();
            let icon_x0 = unrotated_origin.x + local_icon_x - hs;
            let icon_y0 = unrotated_origin.y + local_icon_y - hs;
            let icon_x1 = unrotated_origin.x + local_icon_x + ir.width + hs;
            let icon_y1 = unrotated_origin.y + local_icon_y + ir.height + hs;
            let x0 = sweep_src.x.min(icon_x0);
            let y0 = sweep_src.y.min(icon_y0);
            let x1 = sweep_src.right().max(icon_x1);
            let y1 = sweep_src.bottom().max(icon_y1);
            sweep_src = Rect::new(x0, y0, x1 - x0, y1 - y0);
        }
        let max_r = max_corner_distance(sweep_src, pivot_world) + 4.0;
        if !max_r.is_finite() {
            return CandidateResult::Reject;
        }
        let conservative = Rect::new(
            pivot_world.x - max_r,
            pivot_world.y - max_r,
            2.0 * max_r,
            2.0 * max_r,
        );
        let inter = intersect_rect(conservative, vis_clip);
        return if inter.width <= 0.0 || inter.height <= 0.0 {
            CandidateResult::OffscreenCovered(id)
        } else {
            CandidateResult::Reject
        };
    };

    let item = &dl.items[item_idx as usize];
    if item.scene_element_idx.is_none() || item.has_filter_op {
        return CandidateResult::Reject;
    }
    let DisplayPayload::Element {
        element: pe,
        part: ElementPart::Full,
    } = &item.payload
    else {
        return CandidateResult::Reject;
    };

    // 3. 严格纯图标前景载荷校验（无背景、无边框、无阴影、无外轮廓、无文本/装饰/图像/光标）。
    let Some(icon) = pe.icon.as_ref() else {
        return CandidateResult::Reject;
    };
    if !is_pure_icon_element(pe, pt, item) {
        return CandidateResult::Reject;
    }
    if pt.effects.is_effectively_invisible(item.effect_id) {
        return CandidateResult::OffscreenCovered(id);
    }

    // 4. 经单源三泳道着色分类解析操作（Lane 1 单色与 Lane 2 多色/双色调/半透明均支持离载）。
    let (layers, plan) = resolve_icon_layers_and_ops(
        icon,
        pe.resolved,
        pe.paint_visuals.as_deref(),
        scene.palette,
    );
    if matches!(plan, IconPaintPlan::Empty) {
        return CandidateResult::OffscreenCovered(id);
    }

    // 5. 校验变换树：祖先恒为纯平移，自身世界矩阵严格匹配 R(start_deg) 绕固定枢轴旋转。
    let Some((pivot_world, unrotated_origin_world)) =
        verify_pure_spin_transform(pt, item, scene_el.rect(), pe, spin.start_deg)
    else {
        return CandidateResult::Reject;
    };
    let icon_rect = icon.rect();
    let icon_orig = icon.origin();
    let icon_origin_world = Point::new(
        unrotated_origin_world.x + icon_orig.x,
        unrotated_origin_world.y + icon_orig.y,
    );

    // 6. 计算全角度保守扫掠包围盒并提取祖先裁剪链。
    let half_stroke = icon.stroke_pad_logical();
    let icon_world_box = Rect::new(
        unrotated_origin_world.x + icon_rect.x - half_stroke,
        unrotated_origin_world.y + icon_rect.y - half_stroke,
        icon_rect.width + 2.0 * half_stroke,
        icon_rect.height + 2.0 * half_stroke,
    );
    let max_radius = max_corner_distance(icon_world_box, pivot_world) + 2.0 / dpi_scale;
    if !max_radius.is_finite() || max_radius <= 0.0 {
        return CandidateResult::Reject;
    }
    let sweep_bounds_world = Rect::new(
        pivot_world.x - max_radius,
        pivot_world.y - max_radius,
        2.0 * max_radius,
        2.0 * max_radius,
    );

    let Some(clip_chain) = collect_compositor_clip_chain(pt, item.clip_id) else {
        return CandidateResult::Reject;
    };
    if clip_chain.is_empty() {
        return CandidateResult::OffscreenCovered(id);
    }
    let clip_node = pt.clips.get(item.clip_id);
    if clip_node.is_empty {
        return CandidateResult::OffscreenCovered(id);
    }
    let vp = Rect::new(0.0, 0.0, scene.viewport.width(), scene.viewport.height());
    let visible_sweep =
        intersect_rect(intersect_rect(sweep_bounds_world, clip_node.world_aabb), vp);
    if visible_sweep.width <= 0.0 || visible_sweep.height <= 0.0 {
        return CandidateResult::OffscreenCovered(id);
    }

    // 7. 零上方遮挡检查：展示列表中任意 `other_idx > item_idx` 且非空绘制项与扫掠盒相交即拒绝。
    candidates.clear();
    dl.spatial_grid
        .query_rects(&[sweep_bounds_world], dl.items.len(), candidates);
    for &other_idx in candidates.iter() {
        if other_idx <= item_idx {
            continue;
        }
        let other = &dl.items[other_idx as usize];
        if pt.effects.is_effectively_invisible(other.effect_id)
            || pt.clips.get(other.clip_id).is_empty
        {
            continue;
        }
        let other_bounds = effective_paint_bounds(pt, other);
        let inter = intersect_rect(other_bounds, sweep_bounds_world);
        if inter.width <= 0.0 || inter.height <= 0.0 {
            continue;
        }
        if item_draws_any_pixels(other, pt) {
            return CandidateResult::Reject;
        }
    }
    // 7b. 检查绘制顺序在后的 `backdrop-filter` 反向输入采样域（如 `backdrop-blur` 毛玻璃外扩核）：
    //     即便其自身边框盒不与扫掠盒相交，若模糊采样核覆盖了本图标，也必须留在主交换链中参与背景滤波。
    for &span_idx in dl.backdrop_span_indices.iter() {
        let span = dl.effect_spans[span_idx as usize];
        if span.item_start <= item_idx {
            continue;
        }
        let eff = pt.effects.get(span.effect_id);
        if eff.is_invisible() || pt.clips.get(eff.clip_id).is_empty {
            continue;
        }
        let Some(bf) = eff.backdrop_filter.as_deref() else {
            continue;
        };
        let world = pt
            .transforms
            .world_with_offset(eff.transform_id, eff.local_offset);
        let border_world = world.map_rect(bf.border_rect);
        let [wl, wt, wr, wb] = bf.world_input_outset;
        let input_world = Rect::new(
            border_world.x - wl,
            border_world.y - wt,
            border_world.width + wl + wr,
            border_world.height + wt + wb,
        );
        let inter = intersect_rect(input_world, sweep_bounds_world);
        if inter.width > 0.0 && inter.height > 0.0 {
            return CandidateResult::Reject;
        }
    }

    // 8. 效果树检查与单一隔离不透明度组精确底衬色推导（Lane 1 与 Lane 2 均精确对齐 ≤ 1 LSB）。
    let Some((group_alpha, tint_backdrop)) =
        resolve_opacity_group_backdrop(scene, item.effect_id, sweep_bounds_world, bg_candidates)
    else {
        return CandidateResult::Reject;
    };

    let (ops, mono_effective_tint_srgb) = match plan {
        IconPaintPlan::MaskR8 { rgba, ops } => {
            let eff = match tint_backdrop {
                TintBackdrop::None => rgba,
                TintBackdrop::OpaqueElement(p) | TintBackdrop::RootPalette(p) => {
                    blend_opacity_group_effective_tint(rgba, group_alpha, p)
                }
            };
            (Arc::from(ops), Some(eff))
        }
        IconPaintPlan::ColorRgba8 { ops } => (Arc::from(ops), None),
        IconPaintPlan::Empty => return CandidateResult::OffscreenCovered(id),
    };

    let world = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset);
    let [wa, wb, wc, wd, _, _] = world.components();
    let world_det = wa * wd - wb * wc;
    let auto_mirror = should_auto_mirror_icon(
        icon.flags(),
        pe.resolved.direction(),
        icon.mirror_opt_out(),
        icon.own_transform_identity(),
        world_det,
        icon.transform_origin_default_center(),
    );

    let sprite = CompositorSpriteSpec {
        icon: icon.for_compositor_sprite(),
        ops,
        mono_effective_tint_srgb,
        tint_backdrop,
        group_alpha,
        auto_mirror,
        dpi_scale,
    };
    match can_rasterize_compositor_icon(&sprite, &layers, MAX_COMPOSITOR_SPRITE_DIM) {
        Some(true) => {}
        Some(false) => return CandidateResult::OffscreenCovered(id),
        None => return CandidateResult::Reject,
    }

    CandidateResult::Layer(CompositorOffloadLayer {
        id,
        item_index: item_idx,
        icon_origin_world,
        pivot_world,
        sweep_bounds_world,
        dpi_scale,
        sprite,
        clip_chain: Arc::from(clip_chain),
        animation: CompositorAnimation::LinearInfiniteRotate {
            start_deg: spin.start_deg,
            deg_per_sec: spin.deg_per_sec,
            period_sec: spin.period_sec,
        },
        epoch_start_ms: spin.epoch_start_ms,
        sample_time_ms: spin.sample_time_ms,
    })
}

fn is_pure_icon_element(pe: &PaintElement, pt: &PropertyTrees, item: &DisplayItem) -> bool {
    if !pe.text.is_empty()
        || !pe.decorations.is_empty()
        || !pe.propagated_decorations.is_empty()
        || pe.caret.is_some()
        || pe.image.is_some()
        || pe.checkbox_native_indicator
        || !pe.resolved.is_css_visible()
    {
        return false;
    }
    if pt.effects.get(item.effect_id).has_active_backdrop_filter() {
        return false;
    }
    let style = pe.resolved;
    let visuals = pe.paint_visuals.as_deref();
    if style.background().is_some() || style.shadow().is_some() {
        return false;
    }
    if effective_border_widths(pe.visual, style, visuals)
        .iter()
        .any(|&w| w > 0.0)
    {
        return false;
    }
    if style.outline_width() > 0.0
        && !matches!(
            visuals.map_or(zenui_style::cascade::BorderStyleVal::Solid, |v| {
                v.outline_style
            }),
            zenui_style::cascade::BorderStyleVal::None
        )
    {
        return false;
    }
    if let Some(v) = visuals {
        if v.box_shadows.as_ref().is_some_and(|s| !s.is_empty()) {
            return false;
        }
        if v.bg_layers
            .as_ref()
            .and_then(|l| l.images.as_deref())
            .is_some_and(|i| !i.is_empty())
        {
            return false;
        }
    }
    true
}

fn verify_pure_spin_transform(
    pt: &PropertyTrees,
    item: &DisplayItem,
    border_box: Rect,
    pe: &PaintElement,
    expected_deg: f32,
) -> Option<(Point, Point)> {
    let tnode = pt.transforms.get(item.transform_id);
    if let Some(parent_id) = tnode.parent
        && !pt.transforms.get(parent_id).world.is_pure_translation()
    {
        return None;
    }
    let world = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset);
    let [a, b, c, d, tx, ty] = world.components();
    if !(a.is_finite()
        && b.is_finite()
        && c.is_finite()
        && d.is_finite()
        && tx.is_finite()
        && ty.is_finite())
    {
        return None;
    }
    let (sin_e, cos_e) = expected_deg.to_radians().sin_cos();
    if (a - cos_e).abs() > 1e-3
        || (b - sin_e).abs() > 1e-3
        || (c + sin_e).abs() > 1e-3
        || (d - cos_e).abs() > 1e-3
    {
        return None;
    }
    // `is_pure_icon_element` 已保证四边边框宽度均为 0；按 `transform-box` 与 `pe.padding`
    // 复用与 `layout.rs` 单源一致的参考盒求解，确保 `content-box`/`fill-box` 枢轴零偏移。
    let border_local = Rect::new(0.0, 0.0, border_box.width, border_box.height);
    let padding_rect = taffy::Rect {
        top: pe.padding[0],
        right: pe.padding[1],
        bottom: pe.padding[2],
        left: pe.padding[3],
    };
    let ref_box = transform_reference_box_with_insets(
        border_local,
        taffy::Rect::zero(),
        padding_rect,
        pe.paint_visuals.as_deref(),
    );
    let local_origin = compute_transform_origin(ref_box, pe.paint_visuals.as_deref());
    let pivot_world = world.map_point(local_origin);
    let unrotated_origin_world = Point::new(
        pivot_world.x - local_origin.x,
        pivot_world.y - local_origin.y,
    );
    Some((pivot_world, unrotated_origin_world))
}

fn max_corner_distance(rect: Rect, pivot: Point) -> f32 {
    let corners = [
        (rect.x, rect.y),
        (rect.right(), rect.y),
        (rect.right(), rect.bottom()),
        (rect.x, rect.bottom()),
    ];
    corners
        .into_iter()
        .map(|(cx, cy)| (cx - pivot.x).hypot(cy - pivot.y))
        .fold(0.0_f32, f32::max)
}

/// 沿 `ClipTree` 向上提取可由硬件合成器表达的矩形/圆角裁剪链（外层在前，内层在后）；
/// 遇 `ClipPath`、非纯平移裁剪变换或非等轴椭圆圆角返回 `None`。
fn collect_compositor_clip_chain(
    pt: &PropertyTrees,
    clip_id: ClipId,
) -> Option<Vec<CompositorClip>> {
    let mut rev_clips = Vec::new();
    let mut cur = clip_id;
    loop {
        let node = pt.clips.get(cur);
        if node.is_empty {
            return Some(Vec::new());
        }
        let tr = pt
            .transforms
            .world_with_offset(node.transform_id, node.local_offset);
        let shift = tr.pure_translation()?;
        match &node.shape {
            ClipShape::Rect(r) => {
                let wr = Rect::new(r.x + shift.x, r.y + shift.y, r.width, r.height);
                rev_clips.push(CompositorClip {
                    rect_world: wr,
                    radii: [0.0; 4],
                });
            }
            ClipShape::RoundedRect { rect, radii } => {
                let wr = Rect::new(rect.x + shift.x, rect.y + shift.y, rect.width, rect.height);
                let flat_r = uniform_circular_radii(*radii)?;
                rev_clips.push(CompositorClip {
                    rect_world: wr,
                    radii: flat_r,
                });
            }
            ClipShape::ClipPath(_) => return None,
        }
        match node.parent {
            Some(p) => cur = p,
            None => break,
        }
    }
    rev_clips.reverse();
    // 折叠相邻纯轴对齐矩形，减少不必要的外层裁剪视觉节点。
    let mut collapsed: Vec<CompositorClip> = Vec::with_capacity(rev_clips.len());
    for clip in rev_clips {
        let is_rect = clip.radii == [0.0; 4];
        if is_rect
            && let Some(last) = collapsed.last_mut()
            && last.radii == [0.0; 4]
        {
            let inter = intersect_rect(last.rect_world, clip.rect_world);
            if inter.width <= 0.0 || inter.height <= 0.0 {
                return Some(Vec::new());
            }
            last.rect_world = inter;
            continue;
        }
        collapsed.push(clip);
    }
    Some(collapsed)
}

fn uniform_circular_radii(radii: CornerRadii) -> Option<[f32; 4]> {
    if !radii.is_all_round() {
        return None;
    }
    let corners = [radii.tl, radii.tr, radii.br, radii.bl];
    let mut out = [0.0_f32; 4];
    for (i, (rx, ry)) in corners.into_iter().enumerate() {
        if !(rx.is_finite() && ry.is_finite() && rx >= 0.0 && ry >= 0.0) {
            return None;
        }
        if (rx - ry).abs() > 1e-3 {
            return None;
        }
        out[i] = rx as f32;
    }
    Some(out)
}

fn item_draws_any_pixels(item: &DisplayItem, pt: &PropertyTrees) -> bool {
    match &item.payload {
        DisplayPayload::Scrollbar(_) => true,
        DisplayPayload::Element { element: pe, part } => {
            if !pe.resolved.is_css_visible() {
                return false;
            }
            let has_outline = pe.resolved.outline_width() > 0.0
                && !matches!(
                    pe.paint_visuals
                        .as_deref()
                        .map_or(zenui_style::cascade::BorderStyleVal::Solid, |v| {
                            v.outline_style
                        }),
                    zenui_style::cascade::BorderStyleVal::None
                );
            let has_fg = !pe.text.is_empty()
                || pe.icon.is_some()
                || pe.image.is_some()
                || !pe.decorations.is_empty()
                || !pe.propagated_decorations.is_empty()
                || pe.caret.is_some()
                || pe.checkbox_native_indicator
                || has_outline;
            let has_bg = pe.resolved.background().is_some()
                || pe.resolved.shadow().is_some()
                || effective_border_widths(pe.visual, pe.resolved, pe.paint_visuals.as_deref())
                    .iter()
                    .any(|&w| w > 0.0)
                || pt.effects.get(item.effect_id).has_active_backdrop_filter()
                || pe.paint_visuals.as_deref().is_some_and(|v| {
                    v.box_shadows.as_ref().is_some_and(|s| !s.is_empty())
                        || v.bg_layers
                            .as_ref()
                            .and_then(|l| l.images.as_deref())
                            .is_some_and(|i| !i.is_empty())
                });
            match part {
                ElementPart::Full => has_fg || has_bg,
                ElementPart::BackdropOnly => has_bg,
                ElementPart::ForegroundOnly => has_fg,
            }
        }
    }
}

/// 解析祖先效果树下的单一隔离不透明度组与底衬来源：
/// - 无透明祖先：返回 `Some((1.0, TintBackdrop::None))`；
/// - 单一非嵌套 `0 < α < 1` 隔离不透明度组：校验该组下方在 `sweep_bounds` 内为单一均匀不透明纯色 `P`，
///   并返回底衬是否由不透明绘制元素完全覆盖（[`TintBackdrop::OpaqueElement`] vs [`TintBackdrop::RootPalette`]）；
/// - 嵌套不透明度组、滤镜、混合模式、蒙版、`clip-path` 或非均匀底衬：返回 `None` 退回主渲染路径。
fn resolve_opacity_group_backdrop(
    scene: &Scene,
    start_eid: EffectId,
    sweep_bounds: Rect,
    bg_candidates: &mut Vec<u32>,
) -> Option<(f32, TintBackdrop)> {
    let pt = &scene.property_trees;
    let dl = &scene.display_list;
    let mut opacity_group: Option<(EffectId, f32)> = None;
    let mut cur = start_eid;
    loop {
        let eff = pt.effects.get(cur);
        if eff.needs_offscreen_slot()
            || eff.has_active_backdrop_filter()
            || eff.mix_blend_mode != BlendModeVal::Normal
            || eff.clip_path.is_some()
        {
            return None;
        }
        if eff.opacity < 1.0 - 1e-6 {
            if eff.opacity <= 0.0 || opacity_group.is_some() {
                return None;
            }
            opacity_group = Some((cur, eff.opacity));
        }
        match eff.parent {
            Some(p) => cur = p,
            None => break,
        }
    }

    let Some((group_eid, alpha)) = opacity_group else {
        return Some((1.0, TintBackdrop::None));
    };

    // 组外底衬起点必须为不透明画布清屏色。
    if scene.palette.background[3] != 255 {
        return None;
    }
    let group_span_idx = dl.span_of_effect(group_eid)?;
    let group_start = dl.effect_spans[group_span_idx as usize].item_start;
    let backdrop =
        resolve_uniform_opaque_backdrop_before(scene, group_start, sweep_bounds, bg_candidates)?;
    Some((alpha, backdrop))
}

/// 隔离不透明度组精确代数等效配色公式：`C_eff = round(α·S_rgb + (1 - α)·P)`，保留原 alpha `S_a`（8 位量化误差 ≤ 1 LSB）。
pub(crate) fn blend_opacity_group_effective_tint(
    icon_rgba: [u8; 4],
    group_alpha: f32,
    backdrop_opaque_rgba: [u8; 4],
) -> [u8; 4] {
    let a = group_alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    let mix = |s: u8, p: u8| -> u8 {
        (a * f32::from(s) + inv * f32::from(p))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [
        mix(icon_rgba[0], backdrop_opaque_rgba[0]),
        mix(icon_rgba[1], backdrop_opaque_rgba[1]),
        mix(icon_rgba[2], backdrop_opaque_rgba[2]),
        icon_rgba[3],
    ]
}

fn resolve_uniform_opaque_backdrop_before(
    scene: &Scene,
    group_item_start: u32,
    sweep_bounds: Rect,
    bg_candidates: &mut Vec<u32>,
) -> Option<TintBackdrop> {
    let pt = &scene.property_trees;
    let dl = &scene.display_list;
    let mut color = scene.palette.background;
    if color[3] != 255 {
        return None;
    }
    let mut covered_by_opaque_element = false;

    bg_candidates.clear();
    dl.spatial_grid
        .query_rects(&[sweep_bounds], group_item_start as usize, bg_candidates);

    for &idx in bg_candidates.iter() {
        if idx >= group_item_start {
            continue;
        }
        let item = &dl.items[idx as usize];
        if pt.effects.is_effectively_invisible(item.effect_id)
            || pt.clips.get(item.clip_id).is_empty
        {
            continue;
        }
        let eff_bounds = effective_paint_bounds(pt, item);
        let inter = intersect_rect(eff_bounds, sweep_bounds);
        if inter.width <= 0.0 || inter.height <= 0.0 {
            continue;
        }
        if !item_draws_any_pixels(item, pt) {
            continue;
        }
        let fill = uniform_solid_fill_covering(item, pt, sweep_bounds, scene.palette)?;
        if fill[3] > 0 {
            if fill[3] == 255 {
                covered_by_opaque_element = true;
            }
            color = src_over_opaque(color, fill);
        }
    }
    Some(if covered_by_opaque_element {
        TintBackdrop::OpaqueElement(color)
    } else {
        TintBackdrop::RootPalette(color)
    })
}

/// 校验单个展示项在 `target` 区域内是否严格贡献一块单一均匀纯色（无边框、阴影、渐变、圆角边、
/// 裁剪边或任何前景内容穿入 `target`）；若成立返回其直通 RGBA（透明返回 `[0; 4]`），否则返回 `None`。
fn uniform_solid_fill_covering(
    item: &DisplayItem,
    pt: &PropertyTrees,
    target: Rect,
    palette: RenderPalette,
) -> Option<[u8; 4]> {
    let DisplayPayload::Element { element: pe, part } = &item.payload else {
        return None;
    };
    if matches!(part, ElementPart::ForegroundOnly) {
        return None;
    }
    // 要求无前景内容、无滤镜/混合/蒙版/内阴影/背景图层，且祖先不透明度全为 1.0。
    // 外阴影与非负偏移外轮廓严格绘制在边框盒外部，不侵入本元素平坦内部安全区。
    if !pe.text.is_empty()
        || pe.icon.is_some()
        || pe.image.is_some()
        || !pe.decorations.is_empty()
        || !pe.propagated_decorations.is_empty()
        || pe.caret.is_some()
        || pe.checkbox_native_indicator
    {
        return None;
    }
    let mut cur_e = item.effect_id;
    loop {
        let eff = pt.effects.get(cur_e);
        if eff.needs_offscreen_slot()
            || eff.has_active_backdrop_filter()
            || eff.mix_blend_mode != BlendModeVal::Normal
            || eff.clip_path.is_some()
            || eff.opacity < 1.0 - 1e-6
        {
            return None;
        }
        match eff.parent {
            Some(p) => cur_e = p,
            None => break,
        }
    }
    let mut pad_inset = [0.0_f32; 4];
    if pe.resolved.outline_width() > 0.0
        && pe.resolved.outline_offset() < 0.0
        && !matches!(
            pe.paint_visuals
                .as_deref()
                .map_or(zenui_style::cascade::BorderStyleVal::Solid, |v| {
                    v.outline_style
                }),
            zenui_style::cascade::BorderStyleVal::None
        )
    {
        return None;
    }
    if let Some(v) = pe.paint_visuals.as_deref() {
        if v.box_shadows
            .as_ref()
            .is_some_and(|s| s.iter().any(|sh| sh.inset))
        {
            return None;
        }
        match v.bg_clip {
            zenui_style::cascade::BackgroundBoxVal::BorderBox
            | zenui_style::cascade::BackgroundBoxVal::PaddingBox => {}
            zenui_style::cascade::BackgroundBoxVal::ContentBox => {
                pad_inset = pe.padding;
            }
            zenui_style::cascade::BackgroundBoxVal::Text
            | zenui_style::cascade::BackgroundBoxVal::BorderArea
            | zenui_style::cascade::BackgroundBoxVal::BorderAreaText => return None,
        }
        if let Some(layers) = v.bg_layers.as_ref() {
            if layers.images.as_deref().is_some_and(|i| !i.is_empty()) {
                return None;
            }
            if let Some(clips) = layers.clips.as_deref() {
                for &clip in clips {
                    match clip {
                        zenui_style::cascade::BackgroundBoxVal::BorderBox
                        | zenui_style::cascade::BackgroundBoxVal::PaddingBox => {}
                        zenui_style::cascade::BackgroundBoxVal::ContentBox => {
                            pad_inset = pe.padding;
                        }
                        zenui_style::cascade::BackgroundBoxVal::Text
                        | zenui_style::cascade::BackgroundBoxVal::BorderArea
                        | zenui_style::cascade::BackgroundBoxVal::BorderAreaText => return None,
                    }
                }
            }
        }
    }

    let shift = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset)
        .pure_translation()?;
    let box_world = Rect::new(
        pe.rect.x + shift.x,
        pe.rect.y + shift.y,
        pe.rect.width,
        pe.rect.height,
    );
    let bw = effective_border_widths(pe.visual, pe.resolved, pe.paint_visuals.as_deref());
    let radii = CornerRadii::resolve(
        pe.resolved,
        pe.paint_visuals.as_deref(),
        vello_common::kurbo::Rect::new(
            0.0,
            0.0,
            f64::from(pe.rect.width),
            f64::from(pe.rect.height),
        ),
    );
    let max_r_x = radii.tl.0.max(radii.tr.0).max(radii.br.0).max(radii.bl.0) as f32;
    let max_r_y = radii.tl.1.max(radii.tr.1).max(radii.br.1).max(radii.bl.1) as f32;

    // 校验 `target` 严格落在本元素无边框、无圆角曲面的平坦内部区，且不被任何祖先裁剪边缘切割。
    let safe_x0 = box_world.x + (bw[3] + pad_inset[3]).max(max_r_x) + 1.0;
    let safe_y0 = box_world.y + (bw[0] + pad_inset[0]).max(max_r_y) + 1.0;
    let safe_x1 = box_world.right() - (bw[1] + pad_inset[1]).max(max_r_x) - 1.0;
    let safe_y1 = box_world.bottom() - (bw[2] + pad_inset[2]).max(max_r_y) - 1.0;
    if target.x < safe_x0
        || target.y < safe_y0
        || target.right() > safe_x1
        || target.bottom() > safe_y1
    {
        return None;
    }

    // 校验该底衬元素的每一级祖先裁剪都完整包含 `target`（连同圆角安全内缩）。
    let clips = collect_compositor_clip_chain(pt, item.clip_id)?;
    for clip in &clips {
        let mr = clip.radii.into_iter().fold(0.0_f32, f32::max);
        if target.x < clip.rect_world.x + mr + 1.0
            || target.y < clip.rect_world.y + mr + 1.0
            || target.right() > clip.rect_world.right() - mr - 1.0
            || target.bottom() > clip.rect_world.bottom() - mr - 1.0
        {
            return None;
        }
    }

    let bg_rgba = match pe.resolved.background() {
        Some(c) => resolve_color(c),
        None => {
            // 若背景未设置且存在任何边框，上面已确认 `target` 位于边框内侧安全区，因此此处透明无贡献。
            let _ = palette;
            [0, 0, 0, 0]
        }
    };
    Some(bg_rgba)
}

#[inline]
fn src_over_opaque(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    if src[3] == 255 {
        return src;
    }
    if src[3] == 0 {
        return dst;
    }
    let a = u32::from(src[3]);
    let inv = 255 - a;
    [
        ((u32::from(src[0]) * a + u32::from(dst[0]) * inv + 127) / 255) as u8,
        ((u32::from(src[1]) * a + u32::from(dst[1]) * inv + 127) / 255) as u8,
        ((u32::from(src[2]) * a + u32::from(dst[2]) * inv + 127) / 255) as u8,
        255,
    ]
}

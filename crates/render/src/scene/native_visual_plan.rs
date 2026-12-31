//! Stage 4B-2：广义原生合成器视觉计划 [`NativeVisualPlan`]（`#![forbid(unsafe_code)]`）。
//!
//! 严格守住 ADR-0097 单一权威与绘制所有权分离不变量：
//! - `NativeVisualPlan` **只改变绘制所有权**，完整 `Scene::display_list` 始终是命中测试、UIA、光标、
//!   IME 与离屏读回的唯一权威；
//! - 离屏读回路径通过 [`NativeVisualPlan::omitted_items_for_mode`] 显式禁用全部 DComp 离载省略，
//!   保证离屏读回结果 100% 包含完整 `Scene::display_list`；
//! - 确定性解析求值器 [`evaluate_spin_angle_at_clock`] 与 [`NativeVisualPlan::evaluate_visual_transform`]
//!   直接锚定 `DCOMPOSITION_FRAME_STATISTICS`（`timeFrequency` / `nextEstimatedFrameTime` / `currentTime`）
//!   同源合成器时钟纪元，与 Win32 `IDCompositionAnimation` 零相位漂移。

use std::collections::HashSet;

use zenui_presentation::NodeId;

use crate::layout::geometry::Rect;

use super::Scene;
use super::compositor::{CompositorAnimation, CompositorClip};
use super::visual_slices::{HdrOverlayCandidate, VisualSlice, VisualSlicePlan};

/// 与 Win32 `DCOMPOSITION_FRAME_STATISTICS` 同构的平台无关合成器帧时钟纪元。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeVisualClockEpoch {
    /// 时钟频率（ticks/秒，对应 `DCOMPOSITION_FRAME_STATISTICS.timeFrequency`）。
    pub time_frequency: i64,
    /// 当前查询时刻（对应 `DCOMPOSITION_FRAME_STATISTICS.currentTime`）。
    pub current_time: i64,
    /// 下一合成器锁存起算时刻（对应 `DCOMPOSITION_FRAME_STATISTICS.nextEstimatedFrameTime`）。
    pub next_estimated_frame_time: i64,
}

impl NativeVisualClockEpoch {
    /// 计算 `current_time -> next_estimated_frame_time` 的有界前瞻时间增量（秒，夹紧至 `[0.0, 0.05]`）。
    #[must_use]
    pub fn lead_seconds(self) -> f64 {
        if self.time_frequency <= 0 {
            return 0.0;
        }
        (self
            .next_estimated_frame_time
            .saturating_sub(self.current_time) as f64
            / self.time_frequency as f64)
            .clamp(0.0, 0.05)
    }

    /// 计算任意目标合成器时钟刻度 `frame_clock_ticks` 相对 `next_estimated_frame_time` 的经过秒数。
    #[must_use]
    pub fn elapsed_since_anchor_seconds(self, frame_clock_ticks: i64) -> f64 {
        if self.time_frequency <= 0 {
            return 0.0;
        }
        (frame_clock_ticks.saturating_sub(self.next_estimated_frame_time) as f64)
            / (self.time_frequency as f64)
    }
}

/// 单源解析求值器：按与 Win32 `IDCompositionAnimation` 逐比特同源的公式计算线性无限旋转在起算点
/// 与任意合成器时钟刻度的精确角度（度）。
///
/// 返回 `(angle_at_anchor_deg, angle_at_eval_deg)`：
/// - `angle_at_anchor_deg` 直接传入 `IDCompositionAnimation::AddCubic(0.0, angle_at_anchor_deg, deg_per_sec, 0.0, 0.0)`；
/// - `angle_at_eval_deg` 在任意 `frame_clock_ticks` 下按 `period_sec` 周期折叠，长期运行零相位漂移。
#[must_use]
pub fn evaluate_spin_angle_at_clock(
    start_deg: f32,
    deg_per_sec: f32,
    period_sec: f64,
    clock: NativeVisualClockEpoch,
    frame_clock_ticks: i64,
) -> (f32, f32) {
    let lead_sec = clock.lead_seconds();
    let angle_at_anchor = (f64::from(start_deg) + f64::from(deg_per_sec) * lead_sec) as f32;
    let dt = clock.elapsed_since_anchor_seconds(frame_clock_ticks);
    let wrapped_dt = if period_sec.is_finite() && period_sec > 1e-9 {
        dt.rem_euclid(period_sec)
    } else {
        dt
    };
    let angle_at_eval = (f64::from(angle_at_anchor) + f64::from(deg_per_sec) * wrapped_dt) as f32;
    (angle_at_anchor, angle_at_eval)
}

/// 广义原生子视觉的物理像素 2D 仿射变换求值结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualTransform2d {
    /// 2×3 仿射矩阵 `[a, b, c, d, tx, ty]`（物理像素坐标系）。
    pub matrix: [f32; 6],
    /// 绕 `pivot_phys` 的顺时针旋转角度（度，静态视觉恒为 `0.0`）。
    pub rotation_deg: f32,
    /// 物理像素旋转中心 `(px, py)`。
    pub pivot_phys: (f32, f32),
}

impl VisualTransform2d {
    /// 构造纯平移 2D 变换（静态 HDR / 外部表面子视觉）。
    #[must_use]
    pub const fn translation(tx: f32, ty: f32) -> Self {
        Self {
            matrix: [1.0, 0.0, 0.0, 1.0, tx, ty],
            rotation_deg: 0.0,
            pivot_phys: (tx, ty),
        }
    }

    /// 构造绕物理像素枢轴 `(px, py)` 顺时针旋转 `angle_deg` 的 2D 仿射变换。
    #[must_use]
    pub fn rotation_around(angle_deg: f32, pivot_phys: (f32, f32)) -> Self {
        let rad = f64::from(angle_deg).to_radians();
        let cos = rad.cos() as f32;
        let sin = rad.sin() as f32;
        let (px, py) = pivot_phys;
        let tx = px - cos * px + sin * py;
        let ty = py - sin * px - cos * py;
        Self {
            matrix: [cos, sin, -sin, cos, tx, ty],
            rotation_deg: angle_deg,
            pivot_phys,
        }
    }
}

/// 原生合成器子视觉承担的绘制所有权角色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeVisualRole {
    /// 硬件合成器独立驱动的线性无限旋转精灵（索引指向 `Scene::compositor_motion().layers()`）。
    SpinAnimation {
        /// 在 `CompositorMotionPlan::layers()` 中的下标。
        layer_index: usize,
    },
    /// 满足 `HdrOverlayEligibility` 的独立 FP16 HDR / 外部表面子视觉。
    HdrOverlay {
        /// 外部表面/租约标识。
        surface_tag: u64,
    },
}

/// 单条由原生合成器接管绘制所有权的子视觉描述。
#[derive(Clone, Debug, PartialEq)]
pub struct NativeVisualEntry {
    /// 稳定视觉标识（供 `(visual_id, frame_clock_time) -> VisualTransform2d` 解析求值查询）。
    pub visual_id: u64,
    /// 对应的运行时节点 ID（与 `Scene::display_list` 同源）。
    pub node_id: NodeId,
    /// 在 `Scene::display_list` 中的唯一展示项下标。
    pub item_index: u32,
    /// 视觉角色。
    pub role: NativeVisualRole,
    /// 世界逻辑像素包围盒。
    pub bounds_world: Rect,
    /// 物理像素旋转枢轴（旋转视觉有效；静态视觉取包围盒左上角）。
    pub pivot_phys: (f32, f32),
    /// 窗口 DPI 缩放比。
    pub dpi_scale: f32,
    /// 硬件可表达的祖先裁剪链。
    pub clip_chain: Vec<CompositorClip>,
    /// 硬件周期动画曲线（静态子视觉为 `None`）。
    pub animation: Option<CompositorAnimation>,
}

/// 统一承载旋转离载与 HDR 子视觉的广义绘制所有权 IR。
///
/// 严格不变量：
/// - 仅影响主交换链的绘制省略；命中测试、UIA、IME 与离屏读回始终消费完整 `Scene::display_list`；
/// - `slices` 按绘制序连续无重叠覆盖 `0..display_list.len()`；
/// - `omitted_items_for_mode(true)` 恒返回空切片 `&[]`（离屏读回显式禁用离载省略）。
#[derive(Clone, Debug, PartialEq)]
pub struct NativeVisualPlan {
    /// 按绘制序连续划分的主目标/子视觉切片。
    pub slices: Vec<VisualSlice>,
    /// 由原生合成器独立绘制的子视觉条目表（按 `item_index` 升序排列）。
    pub visuals: Vec<NativeVisualEntry>,
    /// 实时呈现时主交换链可省略的有序展示项下标列表（与 `visuals` 严格 1:1）。
    pub omitted_main_items: Vec<u32>,
    /// 原始 `HdrOverlayEligibility` 逐候选判定结果（供诊断与回退审计）。
    pub hdr_plan: VisualSlicePlan,
}

impl NativeVisualPlan {
    /// 按呈现模式返回主交换链应省略的展示项下标列表：
    /// - `is_offscreen_readback == true` 时强制返回空切片 `&[]`，确保离屏读回包含完整 `Scene::display_list`；
    /// - `is_offscreen_readback == false` 时返回已接管原生子视觉的有序省略下标。
    #[must_use]
    pub fn omitted_items_for_mode(&self, is_offscreen_readback: bool) -> &[u32] {
        if is_offscreen_readback {
            &[]
        } else {
            &self.omitted_main_items
        }
    }

    /// 确定性解析求值器 `(visual_id, frame_clock_time) -> VisualTransform2d`，
    /// 锚定 `DCOMPOSITION_FRAME_STATISTICS` 同源合成器时钟纪元。
    #[must_use]
    pub fn evaluate_visual_transform(
        &self,
        visual_id: u64,
        clock: NativeVisualClockEpoch,
        frame_clock_ticks: i64,
    ) -> Option<VisualTransform2d> {
        let entry = self.visuals.iter().find(|v| v.visual_id == visual_id)?;
        match entry.animation {
            Some(CompositorAnimation::LinearInfiniteRotate {
                start_deg,
                deg_per_sec,
                period_sec,
            }) => {
                let (_, angle) = evaluate_spin_angle_at_clock(
                    start_deg,
                    deg_per_sec,
                    period_sec,
                    clock,
                    frame_clock_ticks,
                );
                Some(VisualTransform2d::rotation_around(angle, entry.pivot_phys))
            }
            None => Some(VisualTransform2d::translation(
                entry.bounds_world.x * entry.dpi_scale,
                entry.bounds_world.y * entry.dpi_scale,
            )),
        }
    }
}

/// 组合 `CompositorMotionPlan` 与 `VisualSlicePlan` 构建统一 [`NativeVisualPlan`]。
pub(super) fn build_native_visual_plan_for_scene(
    scene: &Scene,
    hdr_candidates: &[HdrOverlayCandidate],
    allow_slice_split: bool,
) -> NativeVisualPlan {
    let total_items = scene.display_list.items.len();
    let hdr_plan = scene.plan_visual_slices(hdr_candidates, allow_slice_split);
    let motion = scene.compositor_plan();
    let scale = scene.viewport.scale();

    let mut claimed_items: HashSet<u32> = HashSet::new();
    let mut visuals: Vec<NativeVisualEntry> = Vec::new();

    // 1. 先纳入全部已通过 `HdrOverlayEligibility` 的独立 HDR / 外部表面子视觉。
    for slice in &hdr_plan.slices {
        if let VisualSlice::HdrOverlay {
            node_id,
            surface_tag,
            item_index,
            world_bounds,
            clip_chain,
        } = slice
            && claimed_items.insert(*item_index)
        {
            visuals.push(NativeVisualEntry {
                visual_id: node_id.presentation_key().raw(),
                node_id: *node_id,
                item_index: *item_index,
                role: NativeVisualRole::HdrOverlay {
                    surface_tag: *surface_tag,
                },
                bounds_world: *world_bounds,
                pivot_phys: (world_bounds.x * scale, world_bounds.y * scale),
                dpi_scale: scale,
                clip_chain: clip_chain.clone(),
                animation: None,
            });
        }
    }

    // 2. 纳入全部已通过视觉等价门禁的合成器离载旋转图层（与 HDR 切片按 `item_index` 去重保序）。
    for (layer_index, layer) in motion.layers().iter().enumerate() {
        if !claimed_items.insert(layer.item_index) {
            continue;
        }
        visuals.push(NativeVisualEntry {
            visual_id: layer.id.0.presentation_key().raw(),
            node_id: layer.id.0,
            item_index: layer.item_index,
            role: NativeVisualRole::SpinAnimation { layer_index },
            bounds_world: layer.sweep_bounds_world,
            pivot_phys: (
                layer.pivot_world.x * layer.dpi_scale,
                layer.pivot_world.y * layer.dpi_scale,
            ),
            dpi_scale: layer.dpi_scale,
            clip_chain: layer.clip_chain.to_vec(),
            animation: Some(layer.animation),
        });
    }

    crate::sort_util::sort_by_u64_key(&mut visuals, |v| u64::from(v.item_index));

    // 3. 按绘制序重新划分严格连续不重叠的 `VisualSlice` 序列并产出 1:1 省略表。
    let mut slices = Vec::new();
    let mut omitted_main_items = Vec::with_capacity(visuals.len());
    let mut cursor = 0usize;
    for entry in &visuals {
        let idx = entry.item_index as usize;
        if idx > cursor {
            slices.push(VisualSlice::MainTarget {
                item_range: cursor..idx,
            });
        }
        let surface_tag = match entry.role {
            NativeVisualRole::HdrOverlay { surface_tag } => surface_tag,
            NativeVisualRole::SpinAnimation { .. } => entry.visual_id,
        };
        slices.push(VisualSlice::HdrOverlay {
            node_id: entry.node_id,
            surface_tag,
            item_index: entry.item_index,
            world_bounds: entry.bounds_world,
            clip_chain: entry.clip_chain.clone(),
        });
        omitted_main_items.push(entry.item_index);
        cursor = idx + 1;
    }
    if cursor < total_items {
        slices.push(VisualSlice::MainTarget {
            item_range: cursor..total_items,
        });
    }

    NativeVisualPlan {
        slices,
        visuals,
        omitted_main_items,
        hdr_plan,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spin_angle_evaluator_matches_dcomp_clock_anchor_and_wraps_cleanly() {
        let clock = NativeVisualClockEpoch {
            time_frequency: 10_000_000,
            current_time: 100_000_000,
            // 距下一 VBlank 前瞻 10 ms（0.01 s）。
            next_estimated_frame_time: 100_100_000,
        };
        // 起始 30°，角速度 360°/s（周期 1.0 s）：起算点应精确为 30 + 3.6 = 33.6°。
        let (anchor_deg, at_anchor) =
            evaluate_spin_angle_at_clock(30.0, 360.0, 1.0, clock, clock.next_estimated_frame_time);
        assert!((anchor_deg - 33.6).abs() < 1e-4);
        assert!((at_anchor - 33.6).abs() < 1e-4);

        // 经过精确 1000.25 s 后周期折叠为 +0.25 s（+90°），零长期浮点漂移。
        let ticks_later = clock.next_estimated_frame_time + 10_002_500_000;
        let (_, later_deg) = evaluate_spin_angle_at_clock(30.0, 360.0, 1.0, clock, ticks_later);
        assert!((later_deg - 123.6).abs() < 1e-3, "got {later_deg}");
    }

    #[test]
    fn offscreen_readback_disables_all_omissions() {
        let plan = NativeVisualPlan {
            slices: Vec::new(),
            visuals: Vec::new(),
            omitted_main_items: vec![2, 5],
            hdr_plan: VisualSlicePlan {
                slices: Vec::new(),
                decisions: Vec::new(),
                omitted_main_items: Vec::new(),
            },
        };
        assert_eq!(plan.omitted_items_for_mode(false), &[2, 5]);
        assert!(plan.omitted_items_for_mode(true).is_empty());
    }
}

//! 悬停改变布局（hover-changes-layout）的两遍收敛与振荡锁定状态机。
//!
//! 当 `:hover` 样式影响元素盒尺寸或位置时，第一次构建后指针下的命中目标可能发生变化：
//! - 若第一遍命中结果与输入候选一致，则在 1 遍内收敛；
//! - 若第一遍命中变化，则以新命中目标执行第 2 遍构建；若第 2 遍命中稳定，则在 2 遍内收敛；
//! - 若第 2 遍命中再次翻转（静止指针下的周期振荡），锁定悬停目标、保持场景缓存一致并发出
//!   单次 [`HoverOscillationDiagnostic`]，直至指针移动、快照修订、视口或非指针环境变化才解锁。

use std::fmt;

use zenui_presentation::NodeId;

use crate::layout::geometry::{Point, Viewport};

use super::Scene;

/// 归一化 `f32` 位模式（统一 `-0.0`/`+0.0` 与 `NaN`），确保键值比较与哈希自反一致。
#[inline]
fn canonical_f32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0f32.to_bits()
    } else if value.is_nan() {
        f32::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

/// 悬停收敛锁定的失效键：任一字段变化都会自动解除静止指针振荡锁。
///
/// 刻意不包含悬停目标自身，否则锁定本身会破坏键值稳定性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HoverConvergenceKey {
    point_x_bits: u32,
    point_y_bits: u32,
    snapshot_revision: u64,
    viewport_width_bits: u32,
    viewport_height_bits: u32,
    viewport_scale_bits: u32,
    non_pointer_env_sig: u64,
}

impl HoverConvergenceKey {
    /// 由当前指针坐标、快照版本、视口与非指针环境签名构造收敛键。
    pub fn new(
        point: Point,
        snapshot_revision: u64,
        viewport: Viewport,
        non_pointer_env_sig: u64,
    ) -> Self {
        Self {
            point_x_bits: canonical_f32_bits(point.x),
            point_y_bits: canonical_f32_bits(point.y),
            snapshot_revision,
            viewport_width_bits: canonical_f32_bits(viewport.width()),
            viewport_height_bits: canonical_f32_bits(viewport.height()),
            viewport_scale_bits: canonical_f32_bits(viewport.scale()),
            non_pointer_env_sig,
        }
    }

    /// 键记录的逻辑指针坐标。
    pub fn point(self) -> Point {
        Point::new(
            f32::from_bits(self.point_x_bits),
            f32::from_bits(self.point_y_bits),
        )
    }

    /// 键记录的快照修订号。
    pub const fn snapshot_revision(self) -> u64 {
        self.snapshot_revision
    }

    /// 键记录的非指针环境签名。
    pub const fn non_pointer_env_sig(self) -> u64 {
        self.non_pointer_env_sig
    }
}

/// 静止指针下悬停改变布局未能两遍收敛时产出的可恢复诊断。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoverOscillationDiagnostic {
    point_x_bits: u32,
    point_y_bits: u32,
    initial_candidate: Option<NodeId>,
    pass1_hit: Option<NodeId>,
    pass2_hit: Option<NodeId>,
    locked_hover: Option<NodeId>,
}

impl HoverOscillationDiagnostic {
    /// 触发振荡锁定时的逻辑指针坐标。
    pub fn point(&self) -> Point {
        Point::new(
            f32::from_bits(self.point_x_bits),
            f32::from_bits(self.point_y_bits),
        )
    }

    /// 第一遍构建开始时的悬停候选。
    pub const fn initial_candidate(&self) -> Option<NodeId> {
        self.initial_candidate
    }

    /// 第一遍构建后在指针处命中的目标。
    pub const fn pass1_hit(&self) -> Option<NodeId> {
        self.pass1_hit
    }

    /// 第二遍构建后再次翻转的命中目标。
    pub const fn pass2_hit(&self) -> Option<NodeId> {
        self.pass2_hit
    }

    /// 锁定采用并保持稳定的悬停目标。
    pub const fn locked_hover(&self) -> Option<NodeId> {
        self.locked_hover
    }
}

impl fmt::Display for HoverOscillationDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let point = self.point();
        write!(
            f,
            "hover-layout oscillation detected at ({:.1}, {:.1}): \
             candidate={:?}, pass1={:?}, pass2={:?}; locked hover to {:?}",
            point.x,
            point.y,
            self.initial_candidate,
            self.pass1_hit,
            self.pass2_hit,
            self.locked_hover,
        )
    }
}

/// [`HoverConvergence::resolve_with`] 的单次求解结果。
#[derive(Debug)]
pub struct HoverConvergenceOutcome {
    /// 与最终 `hovered` 严格一致的已构建场景。
    pub scene: Scene,
    /// 最终稳定（或已锁定）的悬停目标。
    pub hovered: Option<NodeId>,
    /// 本次求解实际执行的场景构建遍数（常规 1 或 2 遍；仅自隐藏振荡回退时为 3 遍）。
    pub passes: u8,
    /// 仅在首次进入振荡锁定时为 `Some`；后续同键静止帧为 `None`。
    pub oscillation: Option<HoverOscillationDiagnostic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HoverOscillationLock {
    key: HoverConvergenceKey,
    locked_hover: Option<NodeId>,
}

/// 跨帧静止指针振荡检测滑动窗口上限（足以识别 2/3 周期重复循环）。
const STATIONARY_FLIP_WINDOW_CAP: usize = 8;
/// 连续静止帧命中保持稳定达到该阈值后衰减清空翻转历史，防止很久之前的单次暂态变化污染后续帧。
const STATIONARY_SETTLE_FRAMES: u8 = 120;

/// 宿主无关的悬停布局两遍收敛与静止振荡锁定器。
///
/// 同时覆盖单帧两遍振荡（瞬时 `:hover` 改尺寸）与跨动画帧静止指针振荡
/// （`:hover` 驱动布局过渡使元素在静止指针下形成重复周期循环，如 `A -> None -> A -> None`）；
/// 单次有限路过/返回（`A -> None -> A`）不会误锁。
#[derive(Clone, Debug, Default)]
pub struct HoverConvergence {
    last_committed_hover: Option<NodeId>,
    lock: Option<HoverOscillationLock>,
    stationary_key: Option<HoverConvergenceKey>,
    stationary_flips: Vec<Option<NodeId>>,
    stationary_stable_frames: u8,
}

impl HoverConvergence {
    /// 创建一个未锁定的收敛状态机。
    pub const fn new() -> Self {
        Self {
            last_committed_hover: None,
            lock: None,
            stationary_key: None,
            stationary_flips: Vec::new(),
            stationary_stable_frames: 0,
        }
    }

    /// 清空锁定与最近提交的悬停记录（指针离开窗口、隐藏或销毁时调用）。
    pub fn reset(&mut self) {
        self.last_committed_hover = None;
        self.lock = None;
        self.stationary_key = None;
        self.stationary_flips.clear();
        self.stationary_stable_frames = 0;
    }

    /// 仅解除当前静止指针振荡锁，保留最近一次已提交的悬停记录。
    pub fn clear_lock(&mut self) {
        self.lock = None;
        self.stationary_key = None;
        self.stationary_flips.clear();
        self.stationary_stable_frames = 0;
    }

    /// 当当前收敛键与已锁定键不同时立即解除振荡锁。
    ///
    /// 用于指针移动或环境变化但命中目标恰好仍等于 `locked_hover` 的早返回路径，
    /// 避免旧坐标的静止锁残留到指针移离并再次回到原坐标时。
    pub fn unlock_if_key_differs(&mut self, key: HoverConvergenceKey) {
        if self.lock.is_some_and(|lock| lock.key != key) {
            self.lock = None;
        }
        if self.stationary_key.is_some_and(|sk| sk != key) {
            self.stationary_key = None;
            self.stationary_flips.clear();
            self.stationary_stable_frames = 0;
        }
    }

    /// 当逻辑指针坐标与已锁定坐标不同时立即解除振荡锁。
    pub fn unlock_if_point_differs(&mut self, point: Point) {
        let px = canonical_f32_bits(point.x);
        let py = canonical_f32_bits(point.y);
        if self
            .lock
            .is_some_and(|lock| lock.key.point_x_bits != px || lock.key.point_y_bits != py)
        {
            self.lock = None;
        }
        if self
            .stationary_key
            .is_some_and(|sk| sk.point_x_bits != px || sk.point_y_bits != py)
        {
            self.stationary_key = None;
            self.stationary_flips.clear();
            self.stationary_stable_frames = 0;
        }
    }

    /// 若当前已为 `key` 锁定振荡，返回 `Some(locked_hover)`；键不匹配或未锁定时返回 `None`。
    pub fn locked_hover_for(&self, key: HoverConvergenceKey) -> Option<Option<NodeId>> {
        self.lock
            .filter(|lock| lock.key == key)
            .map(|lock| lock.locked_hover)
    }

    /// 当前是否处于静止指针振荡锁定状态。
    pub const fn is_locked(&self) -> bool {
        self.lock.is_some()
    }

    /// 最近一次已提交的稳定悬停目标。
    pub const fn last_committed_hover(&self) -> Option<NodeId> {
        self.last_committed_hover
    }

    /// 在单次帧内滚动夹取等后处理推进环境签名后，把刚建立的锁定键同步到最终已提交状态。
    pub fn rekey_lock(&mut self, key: HoverConvergenceKey) {
        if let Some(lock) = &mut self.lock {
            lock.key = key;
        }
        if self.stationary_key.is_some() {
            self.stationary_key = Some(key);
        }
    }

    /// 记录同一静止键下的单帧已收敛命中，仅在翻转序列尾部形成重复交替周期（如 `A -> B -> A -> B`
    /// 或 3 周期循环）时返回 `true`；单次有限返回（`A -> B -> A`）不触发锁定，定常帧达到阈值后自动衰减历史。
    fn record_stationary_hit(&mut self, same_stationary: bool, hit: Option<NodeId>) -> bool {
        if !same_stationary || self.stationary_flips.is_empty() {
            self.stationary_flips.clear();
            self.stationary_flips.push(hit);
            self.stationary_stable_frames = 0;
            return false;
        }
        if self.stationary_flips.last().copied() == Some(hit) {
            self.stationary_stable_frames = self.stationary_stable_frames.saturating_add(1);
            if self.stationary_stable_frames >= STATIONARY_SETTLE_FRAMES {
                self.stationary_flips.clear();
                self.stationary_flips.push(hit);
                self.stationary_stable_frames = 0;
            }
            return false;
        }
        self.stationary_stable_frames = 0;
        self.stationary_flips.push(hit);
        if self.stationary_flips.len() > STATIONARY_FLIP_WINDOW_CAP {
            self.stationary_flips.remove(0);
        }
        let len = self.stationary_flips.len();
        for period in 2..=3 {
            if len >= period * 2
                && self.stationary_flips[len - period..len]
                    == self.stationary_flips[len - 2 * period..len - period]
            {
                return true;
            }
        }
        false
    }

    /// 以有界 1–2 遍构建求解悬停与布局的固定点，并在静止指针振荡时锁定。
    ///
    /// 回调约定：
    /// - `build(candidate, first_pass)`: 以 `candidate` 作为悬停目标构建一次场景；仅
    ///   `first_pass == true` 时允许消费本次帧的 `PresentationDelta`。
    /// - `hit_test(scene)`: 在 `key.point()` 上计算宿主语义下的悬停命中目标（如滚动条优先与禁用过滤）。
    /// - `is_valid_hover(scene, id)`: 检查 `id` 在 `scene` 中是否仍然可见且允许保持悬停。
    pub fn resolve_with<E, Build, Hit, Valid>(
        &mut self,
        key: HoverConvergenceKey,
        initial_candidate: Option<NodeId>,
        mut build: Build,
        mut hit_test: Hit,
        mut is_valid_hover: Valid,
    ) -> Result<HoverConvergenceOutcome, E>
    where
        Build: FnMut(Option<NodeId>, bool) -> Result<Scene, E>,
        Hit: FnMut(&Scene) -> Option<NodeId>,
        Valid: FnMut(&Scene, NodeId) -> bool,
    {
        if let Some(lock) = self.lock
            && lock.key == key
        {
            let scene = build(lock.locked_hover, true)?;
            let effective = lock.locked_hover.filter(|&id| is_valid_hover(&scene, id));
            if effective == lock.locked_hover {
                return Ok(HoverConvergenceOutcome {
                    scene,
                    hovered: effective,
                    passes: 1,
                    oscillation: None,
                });
            }
            let settled = build(effective, false)?;
            self.lock = Some(HoverOscillationLock {
                key,
                locked_hover: effective,
            });
            self.last_committed_hover = effective;
            return Ok(HoverConvergenceOutcome {
                scene: settled,
                hovered: effective,
                passes: 2,
                oscillation: None,
            });
        }

        self.lock = None;
        let same_stationary = self.stationary_key == Some(key);
        if !same_stationary {
            self.stationary_key = Some(key);
            self.stationary_flips.clear();
            self.stationary_stable_frames = 0;
        }

        let scene1 = build(initial_candidate, true)?;
        let hit1 = hit_test(&scene1);
        if hit1 == initial_candidate {
            if self.record_stationary_hit(same_stationary, hit1) {
                let (final_scene, locked_hover, passes) =
                    if hit1.is_none_or(|id| is_valid_hover(&scene1, id)) {
                        (scene1, hit1, 1u8)
                    } else {
                        let settled = build(None, false)?;
                        (settled, None, 2u8)
                    };
                self.lock = Some(HoverOscillationLock { key, locked_hover });
                self.stationary_flips.clear();
                self.stationary_stable_frames = 0;
                self.last_committed_hover = locked_hover;
                let diag = HoverOscillationDiagnostic {
                    point_x_bits: key.point_x_bits,
                    point_y_bits: key.point_y_bits,
                    initial_candidate,
                    pass1_hit: hit1,
                    pass2_hit: hit1,
                    locked_hover,
                };
                return Ok(HoverConvergenceOutcome {
                    scene: final_scene,
                    hovered: locked_hover,
                    passes,
                    oscillation: Some(diag),
                });
            }
            self.last_committed_hover = hit1;
            return Ok(HoverConvergenceOutcome {
                scene: scene1,
                hovered: hit1,
                passes: 1,
                oscillation: None,
            });
        }

        let scene2 = build(hit1, false)?;
        let hit2 = hit_test(&scene2);
        if hit2 == hit1 {
            if self.record_stationary_hit(same_stationary, hit1) {
                let (final_scene, locked_hover, passes) =
                    if hit1.is_none_or(|id| is_valid_hover(&scene2, id)) {
                        (scene2, hit1, 2u8)
                    } else {
                        let settled = build(None, false)?;
                        (settled, None, 3u8)
                    };
                self.lock = Some(HoverOscillationLock { key, locked_hover });
                self.stationary_flips.clear();
                self.stationary_stable_frames = 0;
                self.last_committed_hover = locked_hover;
                let diag = HoverOscillationDiagnostic {
                    point_x_bits: key.point_x_bits,
                    point_y_bits: key.point_y_bits,
                    initial_candidate,
                    pass1_hit: hit1,
                    pass2_hit: hit2,
                    locked_hover,
                };
                return Ok(HoverConvergenceOutcome {
                    scene: final_scene,
                    hovered: locked_hover,
                    passes,
                    oscillation: Some(diag),
                });
            }
            self.last_committed_hover = hit1;
            return Ok(HoverConvergenceOutcome {
                scene: scene2,
                hovered: hit1,
                passes: 2,
                oscillation: None,
            });
        }

        // 第 2 遍命中再次翻转：判定为静止指针振荡。若 `hit1` 在第 2 遍场景中仍有效
        // （含 `None` 静息态），直接锁定为 `hit1` 并复用 `scene2`（严格 2 遍，且缓存一致）；
        // 仅当 `hit1` 在 `:hover` 下自隐藏或失效时再回落一次到 `None` 静息态。
        let (final_scene, locked_hover, passes) =
            if hit1.is_none_or(|id| is_valid_hover(&scene2, id)) {
                (scene2, hit1, 2u8)
            } else {
                let settled = build(None, false)?;
                (settled, None, 3u8)
            };

        self.lock = Some(HoverOscillationLock { key, locked_hover });
        self.stationary_flips.clear();
        self.stationary_stable_frames = 0;
        self.last_committed_hover = locked_hover;
        let diag = HoverOscillationDiagnostic {
            point_x_bits: key.point_x_bits,
            point_y_bits: key.point_y_bits,
            initial_candidate,
            pass1_hit: hit1,
            pass2_hit: hit2,
            locked_hover,
        };
        Ok(HoverConvergenceOutcome {
            scene: final_scene,
            hovered: locked_hover,
            passes,
            oscillation: Some(diag),
        })
    }
}

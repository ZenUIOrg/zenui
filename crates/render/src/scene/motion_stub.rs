//! `motion` 特性关闭时的零成本动效占位模块。
//!
//! Layer-2 已在场景构建期拒绝所有 CSS 过渡/动画/`@keyframes` 声明，因此在无 `motion` 构建中
//! 无需编译 `motion_engine` / `motion_pass` / `motion_presence`（约 3.7k 行）与
//! `zenui-style::cascade::animate`（~85 KiB）。

use std::collections::HashSet;

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{NodeId, PresentationSnapshot};
use zenui_style::cascade::KeyframesDef;

use crate::SceneError;
use crate::layout::geometry::Viewport;
use crate::text::{TextContext, TextShaper};

use super::Scene;
use super::interaction::SceneEnv;
use super::motion::Motion;
use super::retained::RetainedLayout;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct MotionKey;

#[derive(Clone, Default)]
pub(super) struct MotionEngineCheckpoint;

#[derive(Default)]
pub(super) struct MotionEngine;

impl MotionEngine {
    pub(super) const fn new() -> Self {
        Self
    }

    pub(super) const fn checkpoint(&self) -> MotionEngineCheckpoint {
        MotionEngineCheckpoint
    }

    pub(super) fn restore(&mut self, _cp: MotionEngineCheckpoint) {}

    pub(super) fn clear_all(&mut self) {}

    pub(super) fn finish_frame_incremental(&mut self) {}

    pub(super) fn finish_frame(&mut self, _keep_keys: &HashSet<MotionKey>) {}
}

#[allow(dead_code)]
pub(super) fn is_builtin_tailwind_keyframe(_def: &KeyframesDef) -> bool {
    false
}

#[derive(Clone, Default)]
pub(super) struct MotionPresenceCheckpoint;

#[derive(Default)]
pub(super) struct MotionPresence;

impl MotionPresence {
    pub(super) const fn new() -> Self {
        Self
    }

    pub(super) const fn checkpoint(&self) -> MotionPresenceCheckpoint {
        MotionPresenceCheckpoint
    }

    pub(super) fn restore(&mut self, _cp: MotionPresenceCheckpoint) {}

    pub(super) const fn is_empty(&self) -> bool {
        true
    }

    pub(super) fn clear_all(&mut self) {}

    pub(super) fn collect_ghost_motion_keys(&self, _out: &mut HashSet<MotionKey>) {}

    pub(super) fn take_entered(&mut self) -> Vec<NodeId> {
        Vec::new()
    }

    pub(super) fn take_exited(&mut self) -> Vec<NodeId> {
        Vec::new()
    }

    pub(super) fn retain_live_records(
        &mut self,
        _scene: &Scene,
        _layout: &RetainedLayout,
        _snapshot: &PresentationSnapshot,
    ) {
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_and_graft_ghosts(
        &mut self,
        _scene: &mut Scene,
        _engine: &mut MotionEngine,
        _now_ms: f64,
        _env: &SceneEnv,
        _viewport: Viewport,
        _shaper: &mut TextShaper,
        _palette: crate::palette::RenderPalette,
    ) -> Result<(Vec<NodeId>, Option<f64>), SceneError> {
        Ok((Vec::new(), None))
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct PreLayoutMotionSummary {
    pub(super) has_running_finite: bool,
    pub(super) has_running_infinite: bool,
    pub(super) has_unoffloadable_infinite: bool,
    pub(super) finite_deadline_ms: Option<f64>,
    pub(super) compositor_spins: Vec<super::compositor::CompositorSpinFact>,
    pub(super) motion_updated_nodes: Vec<TaffyNodeId>,
    pub(super) incremental: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_pre_layout_motion(
    _layout: &mut RetainedLayout,
    _motion: &mut Motion,
    _snapshot: &PresentationSnapshot,
    _viewport: Viewport,
    _env: &SceneEnv,
    _layout_recomputed: bool,
    _shaper: &mut TextShaper,
) -> Result<PreLayoutMotionSummary, SceneError> {
    // 无动效构建不存在任何动画/布局过渡，直接报告 `incremental: true` 以保持 O(K) 增量发射快路径。
    Ok(PreLayoutMotionSummary {
        incremental: true,
        ..PreLayoutMotionSummary::default()
    })
}

pub(super) fn collect_taffy_subtree(
    _tree: &crate::layout::calc_tree::CalcTaffyTree<TextContext>,
    _root: TaffyNodeId,
) -> Vec<TaffyNodeId> {
    Vec::new()
}

pub(super) fn snapshot_target_subtree(
    _layout: &mut RetainedLayout,
    _subtree_nodes: &[TaffyNodeId],
) -> Result<(), SceneError> {
    Ok(())
}

pub(super) fn clear_target_subtree(_layout: &mut RetainedLayout, _subtree_nodes: &[TaffyNodeId]) {}

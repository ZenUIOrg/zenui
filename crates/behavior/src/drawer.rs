//! 抽屉行为：多停靠点、交互式半开模态切换与定向拖拽滑动关闭。
//!
//! 对齐 UI SDK `components/drawer/drawer-api.ts`：
//! - 管理开关状态与停靠点（`SnapPoint`）索引，支持手柄循环/展开/收起/首尾跳转；
//! - `modal_above` 以下停靠点保持页面可交互（`is_interactive() == true`）；
//! - 系统返回（`Back`）在多停靠点且不在最低停靠点时先降一级停靠点再关闭；
//! - 沿抽屉附着边（Bottom/Top/Left/Right）跟踪拖拽位移与速度，松手按速度阈值、
//!   关闭位移比例与已解析停靠点决定关闭、停靠或不可关闭时的轻弹回退（`should_nudge`）。

use crate::kernel::change::{ChangeDetails, ChangeReason, ChangeSource};

/// 抽屉贴附的视口边。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DrawerSide {
    /// 底部抽屉（向下拖关闭）。
    #[default]
    Bottom,
    /// 顶部抽屉（向上拖关闭）。
    Top,
    /// 左侧抽屉（向左拖关闭）。
    Left,
    /// 右侧抽屉（向右拖关闭）。
    Right,
}

impl DrawerSide {
    /// 将 `(dx, dy)` 投影到朝向“关闭方向”的有符号位移（正值表示向关闭边拖动）。
    pub const fn dismiss_axis(self, dx: f32, dy: f32) -> f32 {
        match self {
            Self::Bottom => dy,
            Self::Top => -dy,
            Self::Left => -dx,
            Self::Right => dx,
        }
    }
}

/// 抽屉停靠点规格。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SnapPoint {
    /// 按抽屉内容自身高度/宽度停靠。
    Content,
    /// 按视口主轴尺寸比例停靠（`0.0..=1.0`）。
    Fraction(f32),
    /// 按固定逻辑像素尺寸停靠。
    Pixels(f32),
}

/// 手柄交互引发的停靠点步进动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawerSnapAction {
    /// 循环至下一更高停靠点，到顶后回到最低停靠点（对齐 iOS grabber）。
    Cycle,
    /// 向上展开一级，不循环。
    Expand,
    /// 向下收起一级，不循环。
    Collapse,
    /// 跳到最低停靠点。
    First,
    /// 跳到最高停靠点。
    Last,
}

/// 抽屉行为配置。
#[derive(Clone, Debug, PartialEq)]
pub struct DrawerConfig {
    /// 抽屉附着边。
    pub side: DrawerSide,
    /// 初始开关状态。
    pub initial_open: bool,
    /// 停靠点列表（按升序，从最小到最大；为空时退化为 `[SnapPoint::Content]`）。
    pub snap_points: Vec<SnapPoint>,
    /// 打开时默认进入的停靠点下标。
    pub default_snap_index: usize,
    /// 超过该停靠点下标才启用模态背景阻塞；位于该下标及以下时背景保持可交互。
    pub modal_above: Option<usize>,
    /// 用户是否允许通过关闭手势/Escape/外点关闭。
    pub dismissible: bool,
    /// 触发快速甩动关闭的关闭轴速度阈值（逻辑像素/秒）。
    pub close_velocity_px_per_s: f32,
    /// 拖拽超过当前停靠尺寸的比例阈值即关闭（默认 0.5）。
    pub close_distance_ratio: f32,
}

impl Default for DrawerConfig {
    fn default() -> Self {
        Self {
            side: DrawerSide::Bottom,
            initial_open: false,
            snap_points: vec![SnapPoint::Content],
            default_snap_index: 0,
            modal_above: None,
            dismissible: true,
            close_velocity_px_per_s: 500.0,
            close_distance_ratio: 0.5,
        }
    }
}

/// 活跃的拖拽会话状态。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DrawerDragState {
    /// 是否处于拖拽中。
    pub active: bool,
    /// 沿关闭方向累计位移（正值朝向关闭，负值朝向展开）。
    pub dismiss_offset_px: f32,
    /// 最近一步估算的关闭轴速度（逻辑像素/秒）。
    pub dismiss_velocity_px_per_s: f32,
}

/// 抽屉开关变化。
#[derive(Clone, Debug)]
pub struct DrawerOpenChange {
    /// 目标开关状态。
    pub open: bool,
    /// 变更原因与来源。
    pub details: ChangeDetails,
}

/// 抽屉停靠点变化。
#[derive(Clone, Debug)]
pub struct DrawerSnapChange {
    /// 目标停靠点下标。
    pub snap_index: usize,
    /// 目标停靠点规格。
    pub snap_point: SnapPoint,
    /// 变更原因与来源。
    pub details: ChangeDetails,
}

/// 抽屉一次操作产生的输出。
#[derive(Clone, Debug, Default)]
pub struct DrawerOutcome {
    /// 开关状态变化。
    pub open_change: Option<DrawerOpenChange>,
    /// 停靠点变化。
    pub snap_change: Option<DrawerSnapChange>,
    /// 用户关闭意图因 `dismissible == false` 被拒绝。
    pub dismiss_refused: Option<ChangeDetails>,
    /// 拒绝关闭时是否应触发视觉轻弹反馈（nudge）。
    pub should_nudge: bool,
}

/// 确定性抽屉状态机。
#[derive(Clone, Debug)]
pub struct DrawerModel {
    side: DrawerSide,
    open: bool,
    snap_points: Vec<SnapPoint>,
    default_snap_index: usize,
    snap_index: usize,
    modal_above: Option<usize>,
    dismissible: bool,
    close_velocity_px_per_s: f32,
    close_distance_ratio: f32,
    drag: DrawerDragState,
}

impl DrawerModel {
    /// 按配置新建抽屉状态机。
    pub fn new(mut config: DrawerConfig) -> Self {
        if config.snap_points.is_empty() {
            config.snap_points.push(SnapPoint::Content);
        }
        let default_snap_index = config.default_snap_index.min(config.snap_points.len() - 1);
        Self {
            side: config.side,
            open: config.initial_open,
            snap_points: config.snap_points,
            default_snap_index,
            snap_index: default_snap_index,
            modal_above: config.modal_above,
            dismissible: config.dismissible,
            close_velocity_px_per_s: config.close_velocity_px_per_s.max(0.0),
            close_distance_ratio: config.close_distance_ratio.clamp(0.05, 0.95),
            drag: DrawerDragState::default(),
        }
    }

    /// 抽屉当前是否打开。
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// 当前停靠点下标。
    pub const fn snap_index(&self) -> usize {
        self.snap_index
    }

    /// 当前停靠点规格。
    pub fn snap_point(&self) -> SnapPoint {
        self.snap_points[self.snap_index]
    }

    /// 所有停靠点规格。
    pub fn snap_points(&self) -> &[SnapPoint] {
        &self.snap_points
    }

    /// 当前停靠位置是否允许抽屉后方页面继续交互。
    pub const fn is_interactive(&self) -> bool {
        match self.modal_above {
            Some(threshold) => self.snap_index <= threshold,
            None => false,
        }
    }

    /// 当前是否处于拖拽中。
    pub const fn drag(&self) -> DrawerDragState {
        self.drag
    }

    /// 抽屉附着边。
    pub const fn side(&self) -> DrawerSide {
        self.side
    }

    /// 更新 `dismissible` 门。
    pub fn set_dismissible(&mut self, dismissible: bool) {
        self.dismissible = dismissible;
    }

    /// 打开抽屉（按默认停靠点进入）。
    pub fn open(&mut self, reason: ChangeReason, source: ChangeSource) -> DrawerOutcome {
        if self.open {
            return DrawerOutcome::default();
        }
        self.open = true;
        self.snap_index = self.default_snap_index;
        self.drag = DrawerDragState::default();
        DrawerOutcome {
            open_change: Some(DrawerOpenChange {
                open: true,
                details: ChangeDetails::new(reason, source),
            }),
            snap_change: None,
            dismiss_refused: None,
            should_nudge: false,
        }
    }

    /// 程序化或显式关闭抽屉；非程序化关闭受 `dismissible` 门约束。
    pub fn dismiss(&mut self, reason: ChangeReason, source: ChangeSource) -> DrawerOutcome {
        if !self.open {
            return DrawerOutcome::default();
        }
        let programmatic = matches!(
            reason,
            ChangeReason::Imperative | ChangeReason::Unmount | ChangeReason::ParentClose
        );
        if !self.dismissible && !programmatic {
            return DrawerOutcome {
                open_change: None,
                snap_change: None,
                dismiss_refused: Some(ChangeDetails::new(reason, source)),
                should_nudge: true,
            };
        }
        self.open = false;
        self.drag = DrawerDragState::default();
        DrawerOutcome {
            open_change: Some(DrawerOpenChange {
                open: false,
                details: ChangeDetails::new(reason, source),
            }),
            snap_change: None,
            dismiss_refused: None,
            should_nudge: false,
        }
    }

    /// 系统返回键：处于更高停靠点时先降一级停靠点，已在最低停靠点则尝试关闭。
    pub fn back(&mut self, source: ChangeSource) -> DrawerOutcome {
        if !self.open {
            return DrawerOutcome::default();
        }
        if self.snap_index > 0 {
            return self.snap_to(self.snap_index - 1, ChangeReason::Back, source);
        }
        self.dismiss(ChangeReason::Back, source)
    }

    /// 按手柄动作切换停靠点。
    pub fn step_snap(
        &mut self,
        action: DrawerSnapAction,
        reason: ChangeReason,
        source: ChangeSource,
    ) -> DrawerOutcome {
        if !self.open || self.snap_points.is_empty() {
            return DrawerOutcome::default();
        }
        let count = self.snap_points.len();
        let next = match action {
            DrawerSnapAction::First => 0,
            DrawerSnapAction::Last => count - 1,
            DrawerSnapAction::Cycle => (self.snap_index + 1) % count,
            DrawerSnapAction::Expand => (self.snap_index + 1).min(count - 1),
            DrawerSnapAction::Collapse => self.snap_index.saturating_sub(1),
        };
        self.snap_to(next, reason, source)
    }

    /// 显式切换到指定停靠点。
    pub fn snap_to(
        &mut self,
        index: usize,
        reason: ChangeReason,
        source: ChangeSource,
    ) -> DrawerOutcome {
        if !self.open || self.snap_points.is_empty() {
            return DrawerOutcome::default();
        }
        let clamped = index.min(self.snap_points.len() - 1);
        if clamped == self.snap_index {
            return DrawerOutcome::default();
        }
        self.snap_index = clamped;
        DrawerOutcome {
            open_change: None,
            snap_change: Some(DrawerSnapChange {
                snap_index: clamped,
                snap_point: self.snap_points[clamped],
                details: ChangeDetails::new(reason, source),
            }),
            dismiss_refused: None,
            should_nudge: false,
        }
    }

    /// 开始拖拽抽屉。
    pub fn drag_start(&mut self) -> bool {
        if !self.open {
            return false;
        }
        self.drag = DrawerDragState {
            active: true,
            dismiss_offset_px: 0.0,
            dismiss_velocity_px_per_s: 0.0,
        };
        true
    }

    /// 更新拖拽增量；`dt_ms` 为距上次采样的毫秒间隔。
    pub fn drag_move(&mut self, dx: f32, dy: f32, dt_ms: f32) {
        if !self.drag.active {
            return;
        }
        let axis_delta = self.side.dismiss_axis(dx, dy);
        self.drag.dismiss_offset_px += axis_delta;
        if dt_ms > 0.0 {
            self.drag.dismiss_velocity_px_per_s = axis_delta / (dt_ms / 1000.0);
        }
    }

    /// 结束拖拽并结算停靠点或滑动关闭。
    ///
    /// `resolved_extents_px` 按升序给出每个停靠点在当前视口下的像素展开尺寸（与
    /// `snap_points` 等长）；为空时使用 `fallback_extent_px` 作为唯一停靠点尺寸。
    pub fn drag_end(
        &mut self,
        resolved_extents_px: &[f32],
        fallback_extent_px: f32,
        source: ChangeSource,
    ) -> DrawerOutcome {
        if !self.drag.active {
            return DrawerOutcome::default();
        }
        let drag = self.drag;
        self.drag = DrawerDragState::default();

        let current_extent = resolved_extents_px
            .get(self.snap_index)
            .copied()
            .unwrap_or(fallback_extent_px)
            .max(1.0);
        let projected_extent = current_extent - drag.dismiss_offset_px;
        let lowest_extent = resolved_extents_px
            .first()
            .copied()
            .unwrap_or(fallback_extent_px)
            .max(1.0);

        let fast_dismiss = drag.dismiss_velocity_px_per_s >= self.close_velocity_px_per_s
            && drag.dismiss_offset_px > 0.0
            && (self.snap_index == 0 || projected_extent < lowest_extent);
        let dragged_past_close =
            projected_extent <= lowest_extent * (1.0 - self.close_distance_ratio);

        if fast_dismiss || dragged_past_close {
            let mut outcome = self.dismiss(ChangeReason::Swipe, source);
            if outcome.dismiss_refused.is_some() && self.snap_index != 0 {
                // 不可关闭但拖至最低点以下时回到最低停靠点，并同步汇报 `snap_change`。
                self.snap_index = 0;
                outcome.snap_change = Some(DrawerSnapChange {
                    snap_index: 0,
                    snap_point: self.snap_points[0],
                    details: ChangeDetails::new(ChangeReason::Drag, source),
                });
            }
            return outcome;
        }

        if resolved_extents_px.len() == self.snap_points.len() && !resolved_extents_px.is_empty() {
            let mut best_index = self.snap_index;
            let mut best_dist = f32::INFINITY;
            for (idx, &extent) in resolved_extents_px.iter().enumerate() {
                let dist = (extent - projected_extent).abs();
                if dist < best_dist {
                    best_dist = dist;
                    best_index = idx;
                }
            }
            if best_index != self.snap_index {
                return self.snap_to(best_index, ChangeReason::Drag, source);
            }
        }
        DrawerOutcome::default()
    }

    /// 动态替换停靠点列表；当前下标越界时回退到默认停靠点并报告 `ContentResize`。
    pub fn set_snap_points(&mut self, mut snap_points: Vec<SnapPoint>) -> DrawerOutcome {
        if snap_points.is_empty() {
            snap_points.push(SnapPoint::Content);
        }
        self.snap_points = snap_points;
        self.default_snap_index = self.default_snap_index.min(self.snap_points.len() - 1);
        if self.snap_index < self.snap_points.len() {
            return DrawerOutcome::default();
        }
        self.snap_index = self.default_snap_index;
        DrawerOutcome {
            open_change: None,
            snap_change: Some(DrawerSnapChange {
                snap_index: self.snap_index,
                snap_point: self.snap_points[self.snap_index],
                details: ChangeDetails::new(
                    ChangeReason::ContentResize,
                    ChangeSource::Programmatic,
                ),
            }),
            dismiss_refused: None,
            should_nudge: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_points_interactive_threshold_and_back_step_down() {
        let mut model = DrawerModel::new(DrawerConfig {
            side: DrawerSide::Bottom,
            initial_open: true,
            snap_points: vec![
                SnapPoint::Fraction(0.3),
                SnapPoint::Fraction(0.6),
                SnapPoint::Fraction(0.9),
            ],
            default_snap_index: 1,
            modal_above: Some(0),
            ..Default::default()
        });
        assert!(!model.is_interactive());
        assert_eq!(model.snap_index(), 1);

        // 返回键从 snap 1 降到 snap 0 而不是直接关闭，且进入背景可交互态。
        let first_back = model.back(ChangeSource::Keyboard);
        assert!(first_back.open_change.is_none());
        assert_eq!(
            first_back.snap_change.as_ref().map(|c| c.snap_index),
            Some(0)
        );
        assert!(model.is_interactive());
        assert!(model.is_open());

        // 在最低停靠点再按返回键关闭。
        let second_back = model.back(ChangeSource::Keyboard);
        assert_eq!(
            second_back.open_change.as_ref().map(|c| c.open),
            Some(false)
        );
        assert!(!model.is_open());
    }

    #[test]
    fn swipe_velocity_dismisses_and_non_dismissible_nudges() {
        let mut model = DrawerModel::new(DrawerConfig {
            side: DrawerSide::Bottom,
            initial_open: true,
            snap_points: vec![SnapPoint::Pixels(200.0), SnapPoint::Pixels(500.0)],
            default_snap_index: 0,
            dismissible: true,
            close_velocity_px_per_s: 400.0,
            ..Default::default()
        });

        // 向上拖 260px -> 停靠到 500px。
        assert!(model.drag_start());
        model.drag_move(0.0, -260.0, 200.0);
        let snapped = model.drag_end(&[200.0, 500.0], 200.0, ChangeSource::Touch);
        assert_eq!(snapped.snap_change.as_ref().map(|c| c.snap_index), Some(1));
        assert!(model.is_open());

        // 从最低点快速向下甩动关闭。
        model.snap_to(0, ChangeReason::Imperative, ChangeSource::Programmatic);
        model.set_dismissible(false);
        assert!(model.drag_start());
        model.drag_move(0.0, 120.0, 100.0);
        let refused = model.drag_end(&[200.0, 500.0], 200.0, ChangeSource::Touch);
        assert!(refused.open_change.is_none());
        assert!(refused.dismiss_refused.is_some());
        assert!(refused.should_nudge);
        assert!(model.is_open());

        model.set_dismissible(true);
        assert!(model.drag_start());
        model.drag_move(0.0, 120.0, 100.0);
        let closed = model.drag_end(&[200.0, 500.0], 200.0, ChangeSource::Touch);
        assert_eq!(closed.open_change.as_ref().map(|c| c.open), Some(false));
        assert_eq!(
            closed.open_change.as_ref().map(|c| c.details.reason()),
            Some(ChangeReason::Swipe)
        );
    }

    #[test]
    fn refused_dismiss_from_higher_snap_emits_snap_change_to_zero() {
        let mut model = DrawerModel::new(DrawerConfig {
            side: DrawerSide::Bottom,
            initial_open: true,
            snap_points: vec![SnapPoint::Pixels(200.0), SnapPoint::Pixels(500.0)],
            default_snap_index: 1,
            dismissible: false,
            close_velocity_px_per_s: 400.0,
            ..Default::default()
        });
        assert_eq!(model.snap_index(), 1);
        assert!(model.drag_start());
        model.drag_move(0.0, 420.0, 100.0);
        let refused = model.drag_end(&[200.0, 500.0], 200.0, ChangeSource::Touch);
        assert!(refused.open_change.is_none());
        assert!(refused.dismiss_refused.is_some());
        assert!(refused.should_nudge);
        let snap = refused
            .snap_change
            .expect("resetting snap_index from 1 to 0 must emit snap_change");
        assert_eq!(snap.snap_index, 0);
        assert_eq!(snap.details.reason(), ChangeReason::Drag);
        assert_eq!(model.snap_index(), 0);
    }
}

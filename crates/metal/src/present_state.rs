//! CoreAnimation `CAMetalLayer` 多缓冲呈现与脏区失效状态机。
//!
//! 跨平台纯状态机，镜像 `zenui-dx12::present_state` 的不变量：
//! - 窗口缩放、色彩空间切换、EDR 余量或跨屏通知触发全缓冲重置；
//! - `CAMetalLayer` 不支持 `Present1(pDirtyRects)`，但持久目标与增量重绘仍按精确夹紧后的脏区工作，
//!   并在 `Timeout`/`Occluded`/跳过呈现时保留 `uncommitted_dirty` 防止丢脏。

use zenui_gpu::{AcquireStatus, RectU32};

/// `CAMetalLayer` 单帧呈现计划。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetalPresentPlan {
    /// 无需更新或脏区被完全夹紧为空，跳过本次呈现。
    Skip,
    /// 全帧呈现至当前 `CAMetalDrawable`。
    FullFrame {
        /// 呈现后单调递增的呈现序号预览。
        next_present_seq: u64,
    },
    /// 仅更新精确夹紧后的脏矩形列表（供上游局部编码与只拷贝变化区使用），随后提交 `CAMetalDrawable`。
    Partial {
        /// 严格夹紧在 `[0..width, 0..height]` 内的非空脏矩形列表。
        dirty_rects: Vec<RectU32>,
        /// 呈现后单调递增的呈现序号预览。
        next_present_seq: u64,
    },
}

/// `CAMetalLayer` 三缓冲生命周期与脏区累加状态机。
#[derive(Clone, Debug)]
pub struct MetalSurfacePresentTracker {
    width: u32,
    height: u32,
    drawable_count: usize,
    present_seq: u64,
    warmed_frames: usize,
    uncommitted_dirty: Vec<RectU32>,
    force_full_frame: bool,
}

impl MetalSurfacePresentTracker {
    /// 创建默认三缓冲状态机（初始要求至少完成全缓冲基线预热）。
    #[must_use]
    pub fn new(width: u32, height: u32, drawable_count: usize) -> Self {
        Self {
            width,
            height,
            drawable_count: drawable_count.clamp(2, 3),
            present_seq: 0,
            warmed_frames: 0,
            uncommitted_dirty: Vec::new(),
            force_full_frame: true,
        }
    }

    /// 尺寸、色彩空间、EDR 余量或跨屏变更时调用，重置全部预热与未提交脏区状态。
    pub fn reset_on_reconfigure(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.warmed_frames = 0;
        self.uncommitted_dirty.clear();
        self.force_full_frame = true;
    }

    /// 记录一次跳过/失败的帧脏区，确保下一帧合并补齐。
    pub fn note_skipped_frame(&mut self, frame_damage: &[RectU32]) {
        for &r in frame_damage {
            if let Some(c) = clamp_rect(r, self.width, self.height) {
                self.uncommitted_dirty.push(c);
            }
        }
    }

    /// 规划当前帧的呈现模式。
    #[must_use]
    pub fn plan_frame(&self, frame_damage: &[RectU32], max_dirty_rects: usize) -> MetalPresentPlan {
        if self.width == 0 || self.height == 0 {
            return MetalPresentPlan::Skip;
        }
        let next_seq = self.present_seq.wrapping_add(1);
        if self.force_full_frame || self.warmed_frames < self.drawable_count {
            return MetalPresentPlan::FullFrame {
                next_present_seq: next_seq,
            };
        }
        let mut combined = Vec::with_capacity(self.uncommitted_dirty.len() + frame_damage.len());
        for &r in self.uncommitted_dirty.iter().chain(frame_damage.iter()) {
            if let Some(c) = clamp_rect(r, self.width, self.height) {
                combined.push(c);
            }
        }
        if combined.is_empty() {
            return MetalPresentPlan::Skip;
        }
        if combined.len() > max_dirty_rects.max(1) {
            return MetalPresentPlan::FullFrame {
                next_present_seq: next_seq,
            };
        }
        MetalPresentPlan::Partial {
            dirty_rects: combined,
            next_present_seq: next_seq,
        }
    }

    /// 在 `CAMetalDrawable` 成功提交呈现后推进序列号并清空未提交脏区。
    pub fn commit_presented(&mut self, was_full_frame: bool) {
        self.present_seq = self.present_seq.wrapping_add(1);
        self.uncommitted_dirty.clear();
        if was_full_frame {
            self.warmed_frames = (self.warmed_frames + 1).min(self.drawable_count);
            if self.warmed_frames >= self.drawable_count {
                self.force_full_frame = false;
            }
        }
    }

    /// 归一化 `CAMetalLayer::nextDrawable` 获取结果至平台无关 [`AcquireStatus`]。
    #[must_use]
    pub const fn normalize_drawable_acquire(
        has_drawable: bool,
        reconfigure_needed: bool,
    ) -> AcquireStatus {
        if reconfigure_needed {
            AcquireStatus::Outdated
        } else if has_drawable {
            AcquireStatus::Ok
        } else {
            AcquireStatus::Timeout
        }
    }

    /// 当前已成功呈现序号。
    #[must_use]
    pub const fn present_seq(&self) -> u64 {
        self.present_seq
    }
}

fn clamp_rect(r: RectU32, max_w: u32, max_h: u32) -> Option<RectU32> {
    if r.width == 0 || r.height == 0 || r.x >= max_w || r.y >= max_h {
        return None;
    }
    let x1 = r.x.saturating_add(r.width).min(max_w);
    let y1 = r.y.saturating_add(r.height).min(max_h);
    let w = x1.saturating_sub(r.x);
    let h = y1.saturating_sub(r.y);
    (w > 0 && h > 0).then_some(RectU32::new(r.x, r.y, w, h))
}

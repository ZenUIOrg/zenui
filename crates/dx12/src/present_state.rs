//! DXGI `FLIP_SEQUENTIAL` 精确 `R_cur` 局部呈现状态机（平台无关纯状态核心）。
//!
//! 严格维护成功 `Present1` 单调序列号 `present_seq`、每后备缓冲基线 `buffer_last_present_seq`、
//! 仅记录 `effective_damage_s`（绝不写入合并后的 `R_cur`）的定长 `B - 1` 环
//! `committed_damage_ring`，以及遮挡/超时/跳过期间的 `uncommitted_dirty` 累积器，确保
//! 传给 `Present1(pDirtyRects)` 的矩形集合与写入当前后备缓冲的精确差分区域逐像素一致。

use std::collections::VecDeque;

use zenui_gpu::RectU32;

/// 局部呈现单帧允许的最大脏矩形数；超出时退回全帧呈现避免 DWM 矩形开销过高。
pub const DEFAULT_MAX_DIRTY_RECTS: usize = 16;

/// 局部呈现面积占比回退阈值分子（默认 `75 / 100`，即 75%）。
pub const DEFAULT_MAX_DIRTY_AREA_NUM: u64 = 75;

/// 局部呈现面积占比回退阈值分母（默认 `100`）。
pub const DEFAULT_MAX_DIRTY_AREA_DEN: u64 = 100;

/// `FLIP_SEQUENTIAL` 局部呈现决策阈值配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlipSequentialPolicy {
    /// 合并并夹紧后允许传给 `Present1(pDirtyRects)` 的最大矩形数。
    pub max_dirty_rects: usize,
    /// 合并后脏区精确并集面积占交换链总面积的回退阈值分子。
    pub max_area_ratio_num: u64,
    /// 合并后脏区精确并集面积占交换链总面积的回退阈值分母（必须非零）。
    pub max_area_ratio_den: u64,
}

impl Default for FlipSequentialPolicy {
    fn default() -> Self {
        Self {
            max_dirty_rects: DEFAULT_MAX_DIRTY_RECTS,
            max_area_ratio_num: DEFAULT_MAX_DIRTY_AREA_NUM,
            max_area_ratio_den: DEFAULT_MAX_DIRTY_AREA_DEN,
        }
    }
}

/// 单帧 `FLIP_SEQUENTIAL` 呈现计划。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresentPlan {
    /// 热态下本帧有效增量夹紧至交换链边界后为空，跳过本次 `Present1`（避免传空脏区触发 `DXGI_ERROR_INVALID_CALL`）。
    SkipEmpty,
    /// 整帧传输 `PersistentTarget` 至当前后备缓冲并调用 `Present1(DirtyRectsCount = 0)`。
    FullFrame,
    /// 仅将 `dirty_rects`（即 `R_cur`）更新至当前后备缓冲，并将完全相同的 `dirty_rects` 作为 `pDirtyRects` 传给 `Present1`。
    Partial {
        /// 已夹紧至交换链边界、合并重叠且非空的精确 `R_cur` 脏矩形集合。
        dirty_rects: Vec<RectU32>,
    },
}

/// `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL` 零越界局部呈现状态机。
#[derive(Clone, Debug)]
pub struct FlipSequentialDamageTracker {
    buffer_count: usize,
    present_seq: u64,
    buffer_last_present_seq: Vec<Option<u64>>,
    /// 定长上限 `B - 1` 的已提交增量环；每个元素仅存 `(seq, effective_damage_s)`，绝不存 `R_cur`。
    committed_damage_ring: VecDeque<(u64, Vec<RectU32>)>,
    /// 遮挡、超时或跳过呈现期间尚未提交至屏幕的累积脏区；在下次成功 `Present1` 前永不丢弃。
    uncommitted_dirty: Vec<RectU32>,
    policy: FlipSequentialPolicy,
}

impl FlipSequentialDamageTracker {
    /// 按给定交换链后备缓冲数 `buffer_count`（至少为 2）与策略初始化状态机。
    #[must_use]
    pub fn new(buffer_count: usize, policy: FlipSequentialPolicy) -> Self {
        let count = buffer_count.max(2);
        Self {
            buffer_count: count,
            present_seq: 0,
            buffer_last_present_seq: vec![None; count],
            committed_damage_ring: VecDeque::with_capacity(count.saturating_sub(1)),
            uncommitted_dirty: Vec::new(),
            policy: FlipSequentialPolicy {
                max_dirty_rects: policy.max_dirty_rects.max(1),
                max_area_ratio_num: policy.max_area_ratio_num,
                max_area_ratio_den: policy.max_area_ratio_den.max(1),
            },
        }
    }

    /// 交换链后备缓冲数量 `B`。
    #[must_use]
    pub const fn buffer_count(&self) -> usize {
        self.buffer_count
    }

    /// 仅在 `Present1` 返回成功后递增的单调呈现序列号。
    #[must_use]
    pub const fn present_seq(&self) -> u64 {
        self.present_seq
    }

    /// 当前是否全部 `B` 张后备缓冲均已完成全帧预热基线。
    #[must_use]
    pub fn is_fully_warmed(&self) -> bool {
        self.buffer_last_present_seq.iter().all(Option::is_some)
    }

    /// 当前尚未提交至屏幕的累积脏区切片。
    #[must_use]
    pub fn uncommitted_dirty(&self) -> &[RectU32] {
        &self.uncommitted_dirty
    }

    /// 统一共享重置：清空全部后备缓冲基线与增量历史环。
    ///
    /// 须于交换链创建、`ResizeBuffers`、格式/色彩空间/`WindowsColorMode`/`sdr_white_level_nits`/
    /// `edr_headroom` 切换、设备丢失重建、退出 512px 缩放桶、合成器丢弃，以及每次 `SyncInterval == 0`
    /// 呈现成功后调用。
    pub fn reset_all(&mut self) {
        self.buffer_last_present_seq.fill(None);
        self.committed_damage_ring.clear();
    }

    /// 交换链缓冲数量变化时重新调整状态表并执行统一共享重置。
    pub fn reset_with_buffer_count(&mut self, buffer_count: usize) {
        let count = buffer_count.max(2);
        self.buffer_count = count;
        self.buffer_last_present_seq.clear();
        self.buffer_last_present_seq.resize(count, None);
        self.committed_damage_ring.clear();
    }

    /// 规划当前后备缓冲 `cur_buf` 的本次呈现方案。
    ///
    /// `frame_damage` 为本帧 `PersistentTarget` 的新增脏区（不含 `uncommitted_dirty`，函数内部自动求并）；
    /// `transparent` 为 `true` 表示预乘 Alpha 透明表面（强制全帧）；
    /// `swapchain_size` 为 `(width, height)` 物理像素尺寸。
    #[must_use]
    pub fn plan_present(
        &self,
        cur_buf: usize,
        frame_damage: &[RectU32],
        sync_interval: u32,
        transparent: bool,
        swapchain_size: (u32, u32),
    ) -> PresentPlan {
        let (sw, sh) = swapchain_size;
        if sw == 0 || sh == 0 {
            return PresentPlan::SkipEmpty;
        }

        // 任何全帧强制条件（预热未完成、透明合成表面、SyncInterval == 0、越界缓冲索引）立即走全帧态。
        if cur_buf >= self.buffer_count
            || transparent
            || sync_interval == 0
            || !self.is_fully_warmed()
        {
            return PresentPlan::FullFrame;
        }

        let Some(last_seq) = self.buffer_last_present_seq[cur_buf] else {
            return PresentPlan::FullFrame;
        };
        let Some(delta) = self.present_seq.checked_sub(last_seq) else {
            return PresentPlan::FullFrame;
        };
        let max_history = (self.buffer_count - 1) as u64;
        if delta > max_history {
            return PresentPlan::FullFrame;
        }

        // 计算本帧有效增量 `effective_damage = uncommitted_dirty ∪ frame_damage` 并夹紧至交换链边界。
        let mut effective = Vec::with_capacity(self.uncommitted_dirty.len() + frame_damage.len());
        extend_clamped(&mut effective, &self.uncommitted_dirty, sw, sh);
        extend_clamped(&mut effective, frame_damage, sw, sh);

        if effective.is_empty() {
            return PresentPlan::SkipEmpty;
        }

        // 热态精确差分并集：`R_cur = effective_damage ∪ ⋃_{s = last_seq + 1}^{present_seq} committed_damage(s)`。
        let mut r_cur = effective;
        if delta > 0 {
            for seq in (last_seq + 1)..=self.present_seq {
                let Some((_, hist_rects)) = self
                    .committed_damage_ring
                    .iter()
                    .find(|(entry_seq, _)| *entry_seq == seq)
                else {
                    // 历史环缺少中间序号（如非 FIFO 跳跃或状态不一致），安全退回全帧。
                    return PresentPlan::FullFrame;
                };
                extend_clamped(&mut r_cur, hist_rects, sw, sh);
            }
        }

        let merged = merge_and_dedup_rects(r_cur);
        if merged.is_empty() {
            return PresentPlan::SkipEmpty;
        }

        if merged.len() > self.policy.max_dirty_rects {
            return PresentPlan::FullFrame;
        }

        let total_area = u128::from(sw) * u128::from(sh);
        let dirty_area = u128::from(exact_union_area(&merged));
        if dirty_area.saturating_mul(u128::from(self.policy.max_area_ratio_den))
            > total_area.saturating_mul(u128::from(self.policy.max_area_ratio_num))
        {
            return PresentPlan::FullFrame;
        }

        PresentPlan::Partial {
            dirty_rects: merged,
        }
    }

    /// 仅在 `Present1` 返回 `OK` 后提交状态转移。
    ///
    /// 写入历史环的始终是 `effective_damage = uncommitted_dirty ∪ frame_damage`（而非 `R_cur`），
    /// 并在 `sync_interval == 0` 时执行统一共享重置以强制下次 `SyncInterval >= 1` 重做全缓冲预热。
    pub fn commit_present_ok(
        &mut self,
        cur_buf: usize,
        frame_damage: &[RectU32],
        sync_interval: u32,
        swapchain_size: (u32, u32),
    ) {
        let (sw, sh) = swapchain_size;
        let mut effective = Vec::with_capacity(self.uncommitted_dirty.len() + frame_damage.len());
        extend_clamped(&mut effective, &self.uncommitted_dirty, sw, sh);
        extend_clamped(&mut effective, frame_damage, sw, sh);
        let effective = merge_and_dedup_rects(effective);

        self.present_seq = self.present_seq.wrapping_add(1);
        self.uncommitted_dirty.clear();

        if sync_interval == 0 || cur_buf >= self.buffer_count {
            self.reset_all();
            return;
        }

        let max_history = self.buffer_count.saturating_sub(1);
        if max_history > 0 {
            while self.committed_damage_ring.len() >= max_history {
                self.committed_damage_ring.pop_front();
            }
            self.committed_damage_ring
                .push_back((self.present_seq, effective));
        }
        self.buffer_last_present_seq[cur_buf] = Some(self.present_seq);
    }

    /// 在遭遇 `Occluded`、超时或跳过/推迟呈现时并入本帧脏区，确保任何未提交像素均不丢失。
    ///
    /// 若持续遮挡导致脏矩形数量超过上限，退化合并为包围盒以保持 `O(1)` 内存上界且零像素漏失。
    pub fn note_present_deferred(&mut self, frame_damage: &[RectU32], swapchain_size: (u32, u32)) {
        let (sw, sh) = swapchain_size;
        if sw == 0 || sh == 0 || frame_damage.is_empty() {
            return;
        }
        extend_clamped(&mut self.uncommitted_dirty, frame_damage, sw, sh);
        self.uncommitted_dirty = merge_and_dedup_rects(std::mem::take(&mut self.uncommitted_dirty));
        if self.uncommitted_dirty.len() > self.policy.max_dirty_rects
            && let Some(bbox) = bounding_rect(&self.uncommitted_dirty)
        {
            self.uncommitted_dirty.clear();
            self.uncommitted_dirty.push(bbox);
        }
    }
}

fn clamp_rect(r: RectU32, sw: u32, sh: u32) -> Option<RectU32> {
    if r.is_empty() || r.x >= sw || r.y >= sh {
        return None;
    }
    let x1 = r.x.saturating_add(r.width).min(sw);
    let y1 = r.y.saturating_add(r.height).min(sh);
    if x1 <= r.x || y1 <= r.y {
        return None;
    }
    Some(RectU32::new(r.x, r.y, x1 - r.x, y1 - r.y))
}

fn extend_clamped(dst: &mut Vec<RectU32>, src: &[RectU32], sw: u32, sh: u32) {
    for &r in src {
        if let Some(clamped) = clamp_rect(r, sw, sh) {
            dst.push(clamped);
        }
    }
}

fn rect_bounds(r: RectU32) -> (u32, u32, u32, u32) {
    (
        r.x,
        r.y,
        r.x.saturating_add(r.width),
        r.y.saturating_add(r.height),
    )
}

fn contains_rect(outer: RectU32, inner: RectU32) -> bool {
    let (out_x0, out_y0, out_x1, out_y1) = rect_bounds(outer);
    let (in_x0, in_y0, in_x1, in_y1) = rect_bounds(inner);
    out_x0 <= in_x0 && out_y0 <= in_y0 && out_x1 >= in_x1 && out_y1 >= in_y1
}

/// 精确无损合并包含、完全相同以及共边/重叠的轴对齐矩形（绝不夸大非重叠矩形并集面积）。
fn merge_and_dedup_rects(mut rects: Vec<RectU32>) -> Vec<RectU32> {
    rects.retain(|r| !r.is_empty());
    let mut changed = true;
    while changed {
        changed = false;
        let mut i = 0;
        while i < rects.len() {
            let mut j = i + 1;
            while j < rects.len() {
                let a = rects[i];
                let b = rects[j];
                if contains_rect(a, b) {
                    rects.swap_remove(j);
                    changed = true;
                    continue;
                }
                if contains_rect(b, a) {
                    rects[i] = b;
                    rects.swap_remove(j);
                    changed = true;
                    continue;
                }
                let (ax0, ay0, ax1, ay1) = rect_bounds(a);
                let (bx0, by0, bx1, by1) = rect_bounds(b);
                // 仅在 X 或 Y 跨度完全一致且另一轴相交或相邻时无损合并，避免引入多余像素。
                if ay0 == by0 && ay1 == by1 && ax0 <= bx1 && bx0 <= ax1 {
                    let x0 = ax0.min(bx0);
                    let x1 = ax1.max(bx1);
                    rects[i] = RectU32::new(x0, ay0, x1 - x0, ay1 - ay0);
                    rects.swap_remove(j);
                    changed = true;
                    continue;
                }
                if ax0 == bx0 && ax1 == bx1 && ay0 <= by1 && by0 <= ay1 {
                    let y0 = ay0.min(by0);
                    let y1 = ay1.max(by1);
                    rects[i] = RectU32::new(ax0, y0, ax1 - ax0, y1 - y0);
                    rects.swap_remove(j);
                    changed = true;
                    continue;
                }
                j += 1;
            }
            i += 1;
        }
    }
    rects.sort_unstable_by_key(|r| (r.y, r.x, r.width, r.height));
    rects
}

fn bounding_rect(rects: &[RectU32]) -> Option<RectU32> {
    let first = *rects.first()?;
    let (mut x0, mut y0, mut x1, mut y1) = rect_bounds(first);
    for &r in &rects[1..] {
        let (rx0, ry0, rx1, ry1) = rect_bounds(r);
        x0 = x0.min(rx0);
        y0 = y0.min(ry0);
        x1 = x1.max(rx1);
        y1 = y1.max(ry1);
    }
    Some(RectU32::new(x0, y0, x1 - x0, y1 - y0))
}

/// 扫描线精确计算矩形集合的并集像素面积（不因矩形重叠而重复计面积）。
fn exact_union_area(rects: &[RectU32]) -> u64 {
    if rects.is_empty() {
        return 0;
    }
    let mut xs = Vec::with_capacity(rects.len() * 2);
    for &r in rects {
        let (x0, _, x1, _) = rect_bounds(r);
        xs.push(x0);
        xs.push(x1);
    }
    xs.sort_unstable();
    xs.dedup();

    let mut total: u64 = 0;
    let mut y_intervals: Vec<(u32, u32)> = Vec::with_capacity(rects.len());
    for pair in xs.windows(2) {
        let x0 = pair[0];
        let x1 = pair[1];
        if x1 <= x0 {
            continue;
        }
        y_intervals.clear();
        for &r in rects {
            let (rx0, ry0, rx1, ry1) = rect_bounds(r);
            if rx0 <= x0 && rx1 >= x1 && ry1 > ry0 {
                y_intervals.push((ry0, ry1));
            }
        }
        if y_intervals.is_empty() {
            continue;
        }
        y_intervals.sort_unstable();
        let mut covered_y: u64 = 0;
        let mut cur_y0 = y_intervals[0].0;
        let mut cur_y1 = y_intervals[0].1;
        for &(ny0, ny1) in &y_intervals[1..] {
            if ny0 <= cur_y1 {
                cur_y1 = cur_y1.max(ny1);
            } else {
                covered_y = covered_y.saturating_add(u64::from(cur_y1 - cur_y0));
                cur_y0 = ny0;
                cur_y1 = ny1;
            }
        }
        covered_y = covered_y.saturating_add(u64::from(cur_y1 - cur_y0));
        total = total.saturating_add(u64::from(x1 - x0).saturating_mul(covered_y));
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triple_buffer_warmup_then_exact_partial_union() {
        let mut tracker = FlipSequentialDamageTracker::new(3, FlipSequentialPolicy::default());
        let size = (1000, 1000);
        let d1 = RectU32::new(10, 10, 40, 40);
        let d2 = RectU32::new(100, 10, 40, 40);
        let d3 = RectU32::new(200, 10, 40, 40);
        let d4 = RectU32::new(300, 10, 40, 40);

        // 预热 3 张后备缓冲：全部走 FullFrame。
        for (buf, dmg) in [(0, d1), (1, d2), (2, d3)] {
            assert!(!tracker.is_fully_warmed());
            assert_eq!(
                tracker.plan_present(buf, &[dmg], 1, false, size),
                PresentPlan::FullFrame
            );
            tracker.commit_present_ok(buf, &[dmg], 1, size);
        }
        assert!(tracker.is_fully_warmed());
        assert_eq!(tracker.present_seq(), 3);

        // 第 4 帧轮回至 buf 0（last_seq = 1）：必须合并 seq=2(d2)、seq=3(d3) 与本帧 d4，不含 seq=1(d1)！
        let plan = tracker.plan_present(0, &[d4], 1, false, size);
        assert_eq!(
            plan,
            PresentPlan::Partial {
                dirty_rects: vec![d2, d3, d4]
            }
        );
        tracker.commit_present_ok(0, &[d4], 1, size);

        // 第 5 帧轮回至 buf 1（last_seq = 2）：验证历史环仅存 effective_damage(d4)，不把 d2 重复污染进 seq=4！
        let d5 = RectU32::new(400, 10, 40, 40);
        let plan5 = tracker.plan_present(1, &[d5], 1, false, size);
        assert_eq!(
            plan5,
            PresentPlan::Partial {
                dirty_rects: vec![d3, d4, d5]
            }
        );
    }

    #[test]
    fn sync_interval_zero_triggers_full_reset_and_rewarmup() {
        let mut tracker = FlipSequentialDamageTracker::new(3, FlipSequentialPolicy::default());
        let size = (800, 600);
        let d = RectU32::new(0, 0, 20, 20);
        for buf in 0..3 {
            tracker.commit_present_ok(buf, &[d], 1, size);
        }
        assert!(tracker.is_fully_warmed());

        // SyncInterval == 0 强制走全帧并在成功后执行共享重置。
        assert_eq!(
            tracker.plan_present(0, &[d], 0, false, size),
            PresentPlan::FullFrame
        );
        tracker.commit_present_ok(0, &[d], 0, size);
        assert!(!tracker.is_fully_warmed());
        assert_eq!(tracker.present_seq(), 4);

        // 切回 SyncInterval == 1 后必须重新预热全部 3 张缓冲才恢复 Partial。
        for buf in [1, 2, 0] {
            assert_eq!(
                tracker.plan_present(buf, &[d], 1, false, size),
                PresentPlan::FullFrame
            );
            tracker.commit_present_ok(buf, &[d], 1, size);
        }
        assert!(tracker.is_fully_warmed());
        assert!(matches!(
            tracker.plan_present(1, &[d], 1, false, size),
            PresentPlan::Partial { .. }
        ));
    }

    #[test]
    fn occluded_damage_accumulates_and_empty_clamped_skips() {
        let mut tracker = FlipSequentialDamageTracker::new(2, FlipSequentialPolicy::default());
        let size = (400, 300);
        let a = RectU32::new(10, 10, 20, 20);
        let b = RectU32::new(50, 50, 30, 30);
        tracker.commit_present_ok(0, &[a], 1, size);
        tracker.commit_present_ok(1, &[a], 1, size);

        // 完全越界的脏区夹紧后为空 -> SkipEmpty（绝不向 DXGI 传空 pDirtyRects）。
        let oob = RectU32::new(500, 500, 50, 50);
        assert_eq!(
            tracker.plan_present(0, &[oob], 1, false, size),
            PresentPlan::SkipEmpty
        );
        assert_eq!(tracker.present_seq(), 2);

        // 遮挡期间记录脏区 b；下一帧新增 c 时必须同时包含历史 a(seq=2)、未提交 b 与本帧 c。
        tracker.note_present_deferred(&[b], size);
        let c = RectU32::new(120, 120, 10, 10);
        assert_eq!(
            tracker.plan_present(0, &[c], 1, false, size),
            PresentPlan::Partial {
                dirty_rects: vec![a, b, c]
            }
        );
        tracker.commit_present_ok(0, &[c], 1, size);
        assert!(tracker.uncommitted_dirty().is_empty());
    }

    #[test]
    fn transparent_surface_and_area_or_count_overflow_fall_back_to_full_frame() {
        let mut tracker = FlipSequentialDamageTracker::new(2, FlipSequentialPolicy::default());
        let size = (100, 100);
        let tiny = RectU32::new(0, 0, 5, 5);
        tracker.commit_present_ok(0, &[tiny], 1, size);
        tracker.commit_present_ok(1, &[tiny], 1, size);

        // 透明表面始终走全帧。
        assert_eq!(
            tracker.plan_present(0, &[tiny], 1, true, size),
            PresentPlan::FullFrame
        );

        // 重叠矩形按精确并集面积计算：两块重叠的 60x100 覆盖 70%（<= 75%），应保持 Partial。
        let r1 = RectU32::new(0, 0, 60, 100);
        let r2 = RectU32::new(10, 0, 60, 100);
        assert!(matches!(
            tracker.plan_present(0, &[r1, r2], 1, false, size),
            PresentPlan::Partial { .. }
        ));

        // 覆盖 80%（> 75%）退回全帧。
        let huge = RectU32::new(0, 0, 80, 100);
        assert_eq!(
            tracker.plan_present(0, &[huge], 1, false, size),
            PresentPlan::FullFrame
        );

        // 超过 16 个互不相邻矩形退回全帧。
        let many: Vec<RectU32> = (0..17).map(|i| RectU32::new(i * 4, i * 4, 2, 2)).collect();
        assert_eq!(
            tracker.plan_present(0, &many, 1, false, size),
            PresentPlan::FullFrame
        );
    }

    #[test]
    fn non_fifo_jump_beyond_ring_history_falls_back_to_full_frame() {
        let mut tracker = FlipSequentialDamageTracker::new(3, FlipSequentialPolicy::default());
        let size = (500, 500);
        let d = RectU32::new(0, 0, 10, 10);
        tracker.commit_present_ok(0, &[d], 1, size); // seq 1
        tracker.commit_present_ok(1, &[d], 1, size); // seq 2
        tracker.commit_present_ok(2, &[d], 1, size); // seq 3
        // 连续呈现 buf 1 与 buf 2，使 buf 0 落后 4 步（> B - 1 = 2）。
        tracker.commit_present_ok(1, &[d], 1, size); // seq 4
        tracker.commit_present_ok(2, &[d], 1, size); // seq 5
        assert_eq!(
            tracker.plan_present(0, &[d], 1, false, size),
            PresentPlan::FullFrame
        );
    }
}

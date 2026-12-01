use std::ops::AddAssign;

/// 一次快照的运行时性能计数器；各字段从零开始单调递增，读取不会重置。
///
/// [`crate::runtime::Runtime::counters`] 汇总各子系统的累计值；测试与性能
/// 门禁用 [`Counters::delta`] 取两步之间的增量，而不是清零后重测。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Counters {
    /// 行集查询因 revision 变化而重新求值的次数；命中缓存不计数。
    pub query_evals: u64,

    /// 构造共享行集时物化行 ID 的次数；空结果不物化。
    pub id_materializations: u64,

    /// 行集缓存构建次数。
    pub cache_builds: u64,

    /// 查询构建期间实际访问的行数。
    pub row_visits: u64,

    /// 控件挂载次数。
    pub mounts: u64,

    /// 控件卸载次数。
    pub unmounts: u64,

    /// memo 重新求值的次数；脏检查命中缓存不计。
    pub memo_recomputes: u64,

    /// 成功提交的帧数。
    pub commits: u64,

    /// 焦点变化次数，包括清除焦点。
    pub focus_moves: u64,

    /// caret 写入次数。
    pub caret_ops: u64,

    /// 模型读操作次数。
    pub io_reads: u64,

    /// 模型写操作次数；相等写入与 no-op 不计数。
    pub io_writes: u64,

    /// 标题字符串克隆次数。
    pub string_clones: u64,
}

impl Counters {
    /// 逐字段计算 `self - earlier`；计数器倒退的字段记 0（`saturating_sub`）。
    ///
    /// 两次快照应来自同一 runtime 的同一测量窗口；混用不同来源或不同
    /// runtime 的快照没有意义。
    pub fn delta(self, earlier: Counters) -> Counters {
        Counters {
            query_evals: self.query_evals.saturating_sub(earlier.query_evals),
            id_materializations: self
                .id_materializations
                .saturating_sub(earlier.id_materializations),
            cache_builds: self.cache_builds.saturating_sub(earlier.cache_builds),
            row_visits: self.row_visits.saturating_sub(earlier.row_visits),
            mounts: self.mounts.saturating_sub(earlier.mounts),
            unmounts: self.unmounts.saturating_sub(earlier.unmounts),
            memo_recomputes: self.memo_recomputes.saturating_sub(earlier.memo_recomputes),
            commits: self.commits.saturating_sub(earlier.commits),
            focus_moves: self.focus_moves.saturating_sub(earlier.focus_moves),
            caret_ops: self.caret_ops.saturating_sub(earlier.caret_ops),
            io_reads: self.io_reads.saturating_sub(earlier.io_reads),
            io_writes: self.io_writes.saturating_sub(earlier.io_writes),
            string_clones: self.string_clones.saturating_sub(earlier.string_clones),
        }
    }

    /// 所有字段的算术和。
    ///
    /// 只用于同一上下文内的相等/非零比较和粗粒度预算；各字段单位不同，
    /// 这个和不是可比较的工作量。
    pub fn total(self) -> u64 {
        self.query_evals
            + self.id_materializations
            + self.cache_builds
            + self.row_visits
            + self.mounts
            + self.unmounts
            + self.memo_recomputes
            + self.commits
            + self.focus_moves
            + self.caret_ops
            + self.io_reads
            + self.io_writes
            + self.string_clones
    }
}

impl AddAssign for Counters {
    fn add_assign(&mut self, other: Counters) {
        self.query_evals += other.query_evals;
        self.id_materializations += other.id_materializations;
        self.cache_builds += other.cache_builds;
        self.row_visits += other.row_visits;
        self.mounts += other.mounts;
        self.unmounts += other.unmounts;
        self.memo_recomputes += other.memo_recomputes;
        self.commits += other.commits;
        self.focus_moves += other.focus_moves;
        self.caret_ops += other.caret_ops;
        self.io_reads += other.io_reads;
        self.io_writes += other.io_writes;
        self.string_clones += other.string_clones;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_reports_only_the_step() {
        let earlier = Counters {
            mounts: 3,
            io_reads: 3,
            ..Counters::default()
        };
        let now = Counters {
            mounts: 5,
            io_reads: 3,
            ..Counters::default()
        };
        let delta = now.delta(earlier);
        assert_eq!(delta.mounts, 2);
        assert_eq!(delta.io_reads, 0);
        assert_eq!(delta.total(), 2);
    }

    #[test]
    fn add_assign_accumulates_every_field() {
        let one = Counters {
            query_evals: 1,
            id_materializations: 2,
            cache_builds: 12,
            row_visits: 13,
            mounts: 3,
            unmounts: 4,
            memo_recomputes: 5,
            commits: 6,
            focus_moves: 7,
            caret_ops: 8,
            io_reads: 9,
            io_writes: 10,
            string_clones: 11,
        };
        let two = Counters {
            query_evals: 10,
            id_materializations: 20,
            cache_builds: 120,
            row_visits: 130,
            mounts: 30,
            unmounts: 40,
            memo_recomputes: 50,
            commits: 60,
            focus_moves: 70,
            caret_ops: 80,
            io_reads: 90,
            io_writes: 100,
            string_clones: 110,
        };

        let mut total = Counters::default();
        total += one;
        total += two;

        assert_eq!(total.query_evals, 11);
        assert_eq!(total.id_materializations, 22);
        assert_eq!(total.mounts, 33);
        assert_eq!(total.unmounts, 44);
        assert_eq!(total.memo_recomputes, 55);
        assert_eq!(total.commits, 66);
        assert_eq!(total.focus_moves, 77);
        assert_eq!(total.caret_ops, 88);
        assert_eq!(total.io_reads, 99);
        assert_eq!(total.io_writes, 110);
        assert_eq!(total.string_clones, 121);
    }
}

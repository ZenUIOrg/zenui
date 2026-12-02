//! 确定性 fuzz/property 支撑：固定种子 PRNG、语料行与确定性收缩。
//!
//! 本模块不依赖外部 fuzzing 框架。SplitMix64 的固定算法让同一 seed 在任何
//! 平台产生同一序列；收缩器只接受代价严格下降的候选，因此有限步终止。
//! 具体的输入面 harness 在 `tests/property/`，本模块只提供与输入面无关的
//! 机械。
//!
//! ```
//! use zenui_test_support::fuzz::Rng;
//!
//! let mut first = Rng::new(7);
//! let mut second = Rng::new(7);
//! assert_eq!(first.next_u64(), second.next_u64());
//! ```

/// 一次收缩最多接受的步数；每步代价严格下降，正常输入远小于此值。
pub const MAX_SHRINK_STEPS: usize = 10_000;

/// SplitMix64 状态的确定性伪随机数发生器。
///
/// 算法与常量固定；改变它们会让已记录的 seed 失去复现能力，因此只允许在
/// 迁移语料时整体升级并重新生成基线。
#[derive(Clone, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    /// 以一个固定 seed 创建序列；相同 seed 产生相同序列。
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// 下一个 64 位值。
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    /// 下一个 32 位值。
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// `[low, high]` 内均匀分布的整数。
    ///
    /// # Panics
    ///
    /// `low > high` 时 panic。
    pub fn range_i32(&mut self, low: i32, high: i32) -> i32 {
        assert!(low <= high, "range_i32 的上界必须不小于下界");
        let span = (i64::from(high) - i64::from(low) + 1) as u64;
        // 在 i64 内完成加法，满 i32 范围也不会回绕。
        (i64::from(low) + self.below_u64(span) as i64) as i32
    }

    /// `[low, high)` 内均匀分布的浮点数；`low < high` 时不会返回上界。
    ///
    /// # Panics
    ///
    /// `low > high` 或两端非有限时 panic。
    pub fn range_f32(&mut self, low: f32, high: f32) -> f32 {
        assert!(
            low.is_finite() && high.is_finite(),
            "range_f32 的边界必须有限"
        );
        assert!(low <= high, "range_f32 的上界必须不小于下界");
        if low == high {
            return low;
        }
        low + (high - low) * self.unit()
    }

    /// `[0, 1)` 内均匀分布的浮点数。
    pub fn unit(&mut self) -> f32 {
        // 取高 24 位映射到 f32 的精确整数范围，避免低位精度损失。
        (self.next_u64() >> 40) as f32 * (1.0 / (1u64 << 24) as f32)
    }

    /// 硬币。
    pub fn boolean(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }

    /// `[0, bound)` 内的无偏整数。
    ///
    /// # Panics
    ///
    /// `bound == 0` 时 panic。
    pub fn below(&mut self, bound: u32) -> u32 {
        assert!(bound > 0, "below 的上界必须为正");
        self.below_u64(u64::from(bound)) as u32
    }

    /// 从切片中均匀选择一个元素。
    ///
    /// # Panics
    ///
    /// `values` 为空时 panic。
    pub fn pick<'a, T>(&mut self, values: &'a [T]) -> &'a T {
        assert!(!values.is_empty(), "pick 的候选不能为空");
        &values[self.below(values.len() as u32) as usize]
    }

    fn below_u64(&mut self, bound: u64) -> u64 {
        // 拒绝采样去掉 u64 上限不能整除 bound 的尾巴，保持均匀分布。
        let zone = u64::MAX - u64::MAX % bound;
        loop {
            let value = self.next_u64();
            if value < zone {
                return value % bound;
            }
        }
    }
}

/// 一行已剔除注释与空行的语料。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CorpusLine<'a> {
    line: usize,
    text: &'a str,
}

impl<'a> CorpusLine<'a> {
    /// 语料文件内的 1-based 行号，用于失败定位。
    pub const fn line(self) -> usize {
        self.line
    }

    /// 原始文本；保留前后空白，`#` 注释与空行已剔除。
    pub const fn text(self) -> &'a str {
        self.text
    }
}

/// 遍历语料：跳过空行与以 `#` 开头的行，保留其余行原文。
pub fn corpus_lines(corpus: &str) -> impl Iterator<Item = CorpusLine<'_>> {
    corpus.lines().enumerate().filter_map(|(index, text)| {
        let trimmed = text.trim();
        (!trimmed.is_empty() && !trimmed.starts_with('#')).then_some(CorpusLine {
            line: index + 1,
            text,
        })
    })
}

/// 收缩结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Minimized<T> {
    /// 仍能复现失败的最终用例。
    pub case: T,
    /// 实际接受的收缩步数。
    pub accepted: usize,
}

/// 确定性地收缩一个失败用例。
///
/// 每轮按 `candidates` 的返回顺序尝试用例，接受第一个仍然失败且 `cost`
/// 严格更小的候选；`cost` 严格下降保证最多 [`MAX_SHRINK_STEPS`] 步终止。
/// 候选顺序必须稳定，否则最小化结果不可复现。
///
/// # Panics
///
/// `fails(&initial)` 为假时 panic：调用方只能收缩已经复现的失败。
pub fn minimize<T: Clone>(
    initial: T,
    cost: impl Fn(&T) -> usize,
    candidates: impl Fn(&T) -> Vec<T>,
    fails: impl Fn(&T) -> bool,
) -> Minimized<T> {
    assert!(fails(&initial), "只能收缩已经复现的失败用例");
    let mut current = initial;
    let mut current_cost = cost(&current);
    let mut accepted = 0;
    for _ in 0..MAX_SHRINK_STEPS {
        let next = candidates(&current)
            .into_iter()
            .filter(|candidate| cost(candidate) < current_cost)
            .find(|candidate| fails(candidate));
        let Some(candidate) = next else {
            break;
        };
        current_cost = cost(&candidate);
        current = candidate;
        accepted += 1;
    }
    Minimized {
        case: current,
        accepted,
    }
}

/// 文本收缩候选：空串、逐字符删除与前后两半。
///
/// 顺序固定：先空串，再按字符下标删除，最后是两个半段。重复字符会产生
/// 完全相同的候选，收缩器只在仍失败时接受，因此不影响结果。
pub fn text_candidates(text: &str) -> Vec<String> {
    let characters: Vec<char> = text.chars().collect();
    let mut candidates = vec![String::new()];
    if characters.len() <= 1 {
        return candidates;
    }
    for index in 0..characters.len() {
        let mut candidate = String::with_capacity(text.len());
        candidate.extend(&characters[..index]);
        candidate.extend(&characters[index + 1..]);
        candidates.push(candidate);
    }
    let half = characters.len() / 2;
    candidates.push(characters[..half].iter().collect());
    candidates.push(characters[half..].iter().collect());
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixed_seed_produces_the_recorded_sequence() {
        let mut rng = Rng::new(0x5EED_5EED_5EED_5EED);
        let values: Vec<u64> = (0..5).map(|_| rng.next_u64()).collect();
        assert_eq!(
            values,
            vec![
                0xFBFD_33B4_B6E4_D3F7,
                0xE32B_9BC4_598B_0C68,
                0x272A_8535_2B21_BFCF,
                0xAC59_1BE3_8EAC_DFE9,
                0xA2AA_D7F9_9EF8_6EE7,
            ],
            "changing SplitMix64 breaks every recorded seed"
        );
    }

    #[test]
    fn equal_seeds_produce_equal_sequences() {
        let mut first = Rng::new(41);
        let mut second = Rng::new(41);
        for _ in 0..64 {
            assert_eq!(first.next_u64(), second.next_u64());
        }
    }

    #[test]
    fn below_stays_in_range_and_reaches_every_value() {
        let mut rng = Rng::new(9);
        let mut seen = [false; 7];
        for _ in 0..10_000 {
            let value = rng.below(7);
            assert!(value < 7);
            seen[value as usize] = true;
        }
        assert!(seen.iter().all(|hit| *hit), "every residue is reachable");
    }

    #[test]
    fn ranges_follow_their_bounds() {
        let mut rng = Rng::new(17);
        for _ in 0..2_000 {
            let value = rng.range_i32(-4, 9);
            assert!((-4..=9).contains(&value));
            let float = rng.range_f32(0.0, 1.0);
            assert!((0.0..1.0).contains(&float));
        }
        // 满 i32 范围的跨度在 i64 内计算，不会在边界回绕。
        for _ in 0..100 {
            let _ = rng.range_i32(i32::MIN, i32::MAX);
        }
        assert_eq!(rng.range_f32(3.0, 3.0), 3.0);
    }

    #[test]
    fn corpus_skips_comments_blank_lines_and_keeps_whitespace() {
        let lines: Vec<(usize, &str)> = corpus_lines("# note\n\n  w-full \n\t\n#tail\nx")
            .map(|line| (line.line(), line.text()))
            .collect();
        assert_eq!(lines, vec![(3, "  w-full "), (6, "x")]);
    }

    #[test]
    fn minimization_reaches_the_shortest_failing_string() {
        let result = minimize(
            String::from("xx bad yy"),
            |text| text.chars().count(),
            |text: &String| text_candidates(text),
            |text| text.contains("bad"),
        );
        assert_eq!(result.case, "bad");
        assert!(result.accepted > 0);
    }

    #[test]
    fn minimization_keeps_the_initial_case_when_nothing_shrinks() {
        let result = minimize(
            String::from("bad"),
            |text| text.chars().count(),
            |text: &String| text_candidates(text),
            |text| text.contains("bad"),
        );
        assert_eq!(result.case, "bad");
        assert_eq!(result.accepted, 0);
    }
}

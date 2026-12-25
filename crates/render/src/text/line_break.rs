//! S08 统一最优断行引擎（方案 1C）：单次 HarfRust 整形 + 零重整形机会图 + 统一有界 Knuth-Plass DP。
//!
//! 统一覆盖 `text-wrap-style` 全部四种策略：
//! - `auto` / `stable`：贪心断行（`stable` 保证编辑期间前序行零回溯抖动）；
//! - `balance`：保留贪心行数 `N`（`2 <= N <= 10`、片段数 `M <= 256`）的精确固定行数方差最小化 DP，
//!   逐行计入 `text-indent`（含 `hanging`/`each-line`），对近似均衡解施加轻微上宽下窄偏置；
//! - `pretty`：有界 Knuth-Plass DP（`M <= 512` 整段优化，`M > 512` 保留前段贪心仅优化尾窗 6 行），
//!   联合惩罚参差度、相邻行锯齿、孤儿末行与连字符阶梯，硬保证行数不超过贪心基准；
//! - 提交回原生 `parley::Layout<()>`：经 `BreakLines::break_next_with_length` 与
//!   `set_prior_line_width(container_width)` 零重整形落盘，原生保留 `center`/`right`/`justify`、
//!   bidi、caret、selection、词区间、装饰线与 UIA 等价性。

use parley::layout::BreakReason;
use parley::{Alignment, AlignmentOptions, IndentOptions, Layout};
use zenui_style::cascade::{TextIndentFlags, TextWrapStyleVal};

use super::WIDTH_EPSILON;

/// `text-wrap-style: balance` 允许参与均衡优化的最大贪心行数（对齐浏览器 10 行上限）。
const MAX_BALANCE_LINES: usize = 10;
/// `text-wrap-style: balance` 允许参与 DP 的最大机会片段数。
const MAX_BALANCE_UNITS: usize = 256;
/// `text-wrap-style: pretty` 全段 DP 的最大机会片段数；超过后回退尾窗优化。
const MAX_PRETTY_FULL_UNITS: usize = 512;
/// 超长段落 `pretty` 尾窗优化覆盖的末尾行数。
const PRETTY_TAIL_LINES: usize = 6;

/// 机会图中的单个不可再分（常规断行）原子片段。
#[derive(Clone, Copy, Debug)]
pub(super) struct BreakUnit {
    /// 该片段在 `display` 中的 UTF-8 起始字节偏移。
    pub(super) start_byte: usize,
    /// 该片段在 `display` 中的 UTF-8 结束字节偏移（半开）。
    pub(super) end_byte: usize,
    /// 该片段包含的显示字符数（直接对应 `BreakLines::break_next_with_length`）。
    pub(super) char_len: u32,
    /// 该片段作为行内非末段时占用的总前进宽度（含尾部可折叠空格）。
    pub(super) full_advance: f32,
    /// 该片段位于行尾时的非悬挂前进宽度（排除悬挂尾随空白）。
    pub(super) trimmed_advance: f32,
    /// 该片段末尾是否存在显式硬换行（`\n`）。
    pub(super) hard_break_after: bool,
    /// 该片段是否以连字符 `'-'` 收尾（供 `pretty` 惩罚连字符与连续连字符阶梯）。
    pub(super) ends_with_hyphen: bool,
}

/// 逐行 `text-indent` 参数快照（与 Parley `IndentOptions` 同源）。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct IndentSpec {
    pub(crate) amount_px: f32,
    pub(crate) flags: TextIndentFlags,
}

impl IndentSpec {
    pub(crate) const fn to_parley_options(self) -> IndentOptions {
        IndentOptions {
            each_line: self.flags.each_line(),
            hanging: self.flags.hanging(),
        }
    }

    #[inline]
    pub(super) fn line_indent(self, is_scope_line: bool) -> f32 {
        if is_scope_line ^ self.flags.hanging() {
            self.amount_px
        } else {
            0.0
        }
    }
}

/// 计算单行相对于内容起点的有效末端外探宽度（准确计入有符号 `line.metrics().indent`）。
///
/// Parley 的 `Layout::width()` 会把负缩进夹紧到 `0.0`，直接比较会在负 `text-indent` 下误判溢出；
/// 空行（无可见字形宽）外探宽度为 `0.0`，避免正缩进空行误触发截断。
#[inline]
pub(super) fn line_end_extent(line: &parley::Line<'_, ()>) -> f32 {
    let m = line.metrics();
    let visible = (m.advance - m.hanging_advance).max(0.0);
    if visible > 0.0 {
        (visible + m.indent).max(0.0)
    } else {
        0.0
    }
}

/// 计算整份布局在所有行上的最大末端外探宽度（单源用于断行校验、截断判定与 `measure()`）。
pub(super) fn layout_end_extent(layout: &Layout<()>) -> f32 {
    layout
        .lines()
        .map(|l| line_end_extent(&l))
        .fold(0.0_f32, f32::max)
}

/// 单源外联 `break_all_lines` 入口，阻止编译器在 5 个调用点各展开一份 ~76 KiB 内联副本。
#[inline(never)]
fn break_all_lines_outlined(layout: &mut Layout<()>, max_advance: Option<f32>) {
    layout.break_all_lines(max_advance);
}

/// 对已整形的 `Layout<()>` 应用对齐、缩进与 `text-wrap-style` 断行（全程零 HarfRust 重整形）。
pub(crate) fn apply_line_breaking(
    layout: &mut Layout<()>,
    display: &str,
    container_width: f32,
    alignment: Alignment,
    indent: IndentSpec,
    wrap_style: TextWrapStyleVal,
    wrap_enabled: bool,
) {
    layout.set_alignment(alignment, AlignmentOptions::default());
    layout.set_text_indent(indent.amount_px, indent.to_parley_options());

    let width = container_width.max(0.0);
    // 1. 先跑一次原生贪心断行：确定基准行数 `greedy_lines` 与是否可短路。
    break_all_lines_outlined(layout, Some(width));

    if !wrap_enabled
        || matches!(
            wrap_style,
            TextWrapStyleVal::Auto | TextWrapStyleVal::Stable
        )
    {
        return;
    }

    let greedy_lines = layout.len();
    if greedy_lines <= 1 {
        return;
    }
    if wrap_style == TextWrapStyleVal::Balance && greedy_lines > MAX_BALANCE_LINES {
        return;
    }

    // 末尾带悬空 `\n` 时保留 Parley 贪心尾空行语义，直接跳过避免 `break_next_with_length` 吞掉尾空行。
    if display.ends_with('\n') {
        return;
    }

    let greedy_end_extent = layout_end_extent(layout);
    let greedy_line_ends: Vec<usize> = layout.lines().map(|l| l.text_range().end).collect();
    let greedy_had_emergency = layout
        .lines()
        .any(|l| l.break_reason() == BreakReason::Emergency);
    if greedy_had_emergency {
        // 存在超宽词触发紧急断词时，直接复用贪心结果确保不破坏超长词保护。
        return;
    }

    // 2. 零重整形提取机会图：在 `0.0` 宽度且临时清零缩进下触发全部合法常规/显式断点，
    //    并将紧急断点并回所属词，提取完成后立即恢复真实 `text-indent`。
    let units = extract_opportunity_units(layout, display, indent);
    if units.len() <= 1 {
        break_all_lines_outlined(layout, Some(width));
        return;
    }

    let chosen_char_counts = match wrap_style {
        TextWrapStyleVal::Balance => {
            if units.len() > MAX_BALANCE_UNITS {
                None
            } else {
                solve_balance_dp(&units, width, greedy_lines, indent)
            }
        }
        TextWrapStyleVal::Pretty => {
            if units.len() <= MAX_PRETTY_FULL_UNITS {
                solve_pretty_dp(&units, width, greedy_lines, indent, true)
            } else {
                solve_pretty_tail_dp(&units, &greedy_line_ends, display, width, indent)
            }
        }
        TextWrapStyleVal::Auto | TextWrapStyleVal::Stable => None,
    };

    let Some(line_chars) = chosen_char_counts else {
        break_all_lines_outlined(layout, Some(width));
        return;
    };

    // 3. 无损提交回原生 `Layout<()>`，并做严格安全校验（行数、逐行有符号缩进末端宽度与字符完整性）。
    let committed_ok = commit_line_breaks(layout, &line_chars, width);
    let expected_lines = line_chars.len();
    let total_chars: u32 = line_chars.iter().copied().sum();
    let expected_chars = display.chars().count() as u32;
    let width_safe =
        layout_end_extent(layout) <= width.max(greedy_end_extent) + WIDTH_EPSILON * 4.0;
    if !committed_ok
        || layout.len() != expected_lines
        || total_chars != expected_chars
        || !width_safe
    {
        break_all_lines_outlined(layout, Some(width));
    }
}

/// 从已整形的 `Layout` 在 `Some(0.0)` 且无缩进下提取合法常规/显式断行机会单元，
/// 合并 `BreakReason::Emergency` 碎片以免 `overflow-wrap: break-word` 把普通词误拆成单字，
/// 并在返回前恢复 `indent`。
pub(super) fn extract_opportunity_units(
    layout: &mut Layout<()>,
    display: &str,
    indent: IndentSpec,
) -> Vec<BreakUnit> {
    layout.set_text_indent(0.0, IndentOptions::default());
    break_all_lines_outlined(layout, Some(0.0));
    let mut units: Vec<BreakUnit> = Vec::with_capacity(layout.len());
    let mut pending_start: Option<usize> = None;
    let mut pending_full = 0.0_f32;

    for line in layout.lines() {
        let range = line.text_range();
        let metrics = line.metrics();
        let reason = line.break_reason();
        if pending_start.is_none() {
            pending_start = Some(range.start);
        }
        pending_full += metrics.advance;

        if reason == BreakReason::Emergency {
            continue;
        }

        let start = pending_start.take().unwrap_or(range.start);
        let end = range.end;
        let slice = &display[start..end];
        let char_len = slice.chars().count() as u32;
        if char_len == 0 && reason != BreakReason::Explicit {
            pending_full = 0.0;
            continue;
        }
        let trimmed = (pending_full - metrics.hanging_advance).max(0.0);
        let ends_with_hyphen = slice.trim_end().ends_with(['-', '\u{2010}']);
        units.push(BreakUnit {
            start_byte: start,
            end_byte: end,
            char_len,
            full_advance: pending_full,
            trimmed_advance: trimmed,
            hard_break_after: reason == BreakReason::Explicit,
            ends_with_hyphen,
        });
        pending_full = 0.0;
    }
    if let Some(start) = pending_start
        && start < display.len()
    {
        let slice = &display[start..];
        let char_len = slice.chars().count() as u32;
        if char_len > 0 {
            units.push(BreakUnit {
                start_byte: start,
                end_byte: display.len(),
                char_len,
                full_advance: pending_full,
                trimmed_advance: pending_full,
                hard_break_after: false,
                ends_with_hyphen: slice.trim_end().ends_with(['-', '\u{2010}']),
            });
        }
    }
    layout.set_text_indent(indent.amount_px, indent.to_parley_options());
    units
}

struct PrefixTable {
    full: Vec<f64>,
    chars: Vec<u32>,
    hard_breaks: Vec<u32>,
}

impl PrefixTable {
    fn build(units: &[BreakUnit]) -> Self {
        let m = units.len();
        let mut full = Vec::with_capacity(m + 1);
        let mut chars = Vec::with_capacity(m + 1);
        let mut hard_breaks = Vec::with_capacity(m + 1);
        full.push(0.0);
        chars.push(0);
        hard_breaks.push(0);
        for u in units {
            full.push(*full.last().unwrap() + f64::from(u.full_advance));
            chars.push(*chars.last().unwrap() + u.char_len);
            hard_breaks.push(*hard_breaks.last().unwrap() + u32::from(u.hard_break_after));
        }
        Self {
            full,
            chars,
            hard_breaks,
        }
    }

    /// `units[i..j]` 组成单行时的内容宽度（不含行尾悬挂空白，`j > i`）。
    #[inline]
    fn line_width(&self, units: &[BreakUnit], i: usize, j: usize) -> f64 {
        (self.full[j - 1] - self.full[i]) + f64::from(units[j - 1].trimmed_advance)
    }

    /// `units[i..j]` 是否包含位于非末尾位置（`i..j-1`）的强制换行符。
    #[inline]
    fn crosses_hard_break(&self, i: usize, j: usize) -> bool {
        if j <= i + 1 {
            return false;
        }
        self.hard_breaks[j - 1] > self.hard_breaks[i]
    }

    /// `units[i..j]` 的字符总数。
    #[inline]
    fn char_count(&self, i: usize, j: usize) -> u32 {
        self.chars[j] - self.chars[i]
    }
}

/// 判断起始于 `units[start_unit]` 的行是否为 CSS `text-indent` 作用域行（首行或 `each-line` 硬换行后首行）。
#[inline]
fn is_indent_scope_line(
    units: &[BreakUnit],
    start_unit: usize,
    indent: IndentSpec,
    first_unit_is_scope: bool,
) -> bool {
    if start_unit == 0 {
        first_unit_is_scope
    } else {
        indent.flags.each_line() && units[start_unit - 1].hard_break_after
    }
}

/// `text-wrap-style: balance`：固定行数 `target_lines` 下的精确方差最小化 DP。
fn solve_balance_dp(
    units: &[BreakUnit],
    container_width: f32,
    target_lines: usize,
    indent: IndentSpec,
) -> Option<Vec<u32>> {
    let m = units.len();
    let n = target_lines;
    if n < 2 || m < n {
        return None;
    }
    let pref = PrefixTable::build(units);
    let w_cap = f64::from(container_width);
    let eps = f64::from(WIDTH_EPSILON);

    // 计算带逐行缩进且扣除 `(n - 1)` 处行尾悬挂空白后的平均目标填充宽度（用于方差中心）。
    let total_indent_est: f64 = (0..n).map(|k| f64::from(indent.line_indent(k == 0))).sum();
    let hanging_sum: f64 = units
        .iter()
        .map(|u| f64::from((u.full_advance - u.trimmed_advance).max(0.0)))
        .sum();
    let avg_hanging = if m > 0 { hanging_sum / m as f64 } else { 0.0 };
    let est_visual_sum = (pref.full[m] - avg_hanging * (n - 1) as f64 + total_indent_est).max(0.0);
    let mean_target = (est_visual_sum / n as f64).min(w_cap);

    // `dp[k][j]` = 前 `j` 个片段排入恰好 `k` 行的最小代价；`prev[k][j]` 记录上一行起点 `i`。
    let mut dp = vec![vec![f64::INFINITY; m + 1]; n + 1];
    let mut prev = vec![vec![0usize; m + 1]; n + 1];
    dp[0][0] = 0.0;

    for k in 1..=n {
        let j_min = k;
        let j_max = m - (n - k);
        for j in j_min..=j_max {
            let mut best_cost = f64::INFINITY;
            let mut best_i = 0usize;
            for (i, &base) in dp[k - 1].iter().enumerate().take(j).skip(k - 1) {
                if !base.is_finite() {
                    continue;
                }
                if pref.crosses_hard_break(i, j) {
                    continue;
                }
                let line_indent =
                    f64::from(indent.line_indent(is_indent_scope_line(units, i, indent, true)));
                let avail = (w_cap - line_indent).max(0.0);
                let content_w = pref.line_width(units, i, j);
                // 单片段超宽仅在行内只有该单片段时容许。
                if content_w > avail + eps && j > i + 1 {
                    continue;
                }
                let visual_w = (content_w + line_indent).clamp(0.0, w_cap);
                let diff = visual_w - mean_target;
                // 主项：与均宽的平方偏差（最小化行宽方差）；
                // 微弱次项：打破对称平局时倾向轻微上宽下窄（更符合排版视觉重心）。
                let top_heavy_tie = 1e-3 * (k as f64) * visual_w;
                let cost = base + diff * diff + top_heavy_tie;
                if cost < best_cost {
                    best_cost = cost;
                    best_i = i;
                }
            }
            dp[k][j] = best_cost;
            prev[k][j] = best_i;
        }
    }

    if !dp[n][m].is_finite() {
        return None;
    }

    let mut boundaries = Vec::with_capacity(n);
    let mut cur = m;
    for k in (1..=n).rev() {
        let start = prev[k][cur];
        boundaries.push(pref.char_count(start, cur));
        cur = start;
    }
    boundaries.reverse();
    Some(boundaries)
}

/// `text-wrap-style: pretty`：全段 Knuth-Plass DP（严格不增加行数，惩罚参差、孤儿末行与连字符阶梯）。
fn solve_pretty_dp(
    units: &[BreakUnit],
    container_width: f32,
    max_lines: usize,
    indent: IndentSpec,
    first_unit_is_scope: bool,
) -> Option<Vec<u32>> {
    let m = units.len();
    if m < 2 || max_lines < 2 {
        return None;
    }
    let pref = PrefixTable::build(units);
    let w_cap = f64::from(container_width);
    let max_possible_avail = (w_cap - f64::from(indent.amount_px.min(0.0))).max(0.0);
    let eps = f64::from(WIDTH_EPSILON);

    #[derive(Clone, Copy)]
    struct Node {
        cost: f64,
        lines: usize,
        prev_unit: usize,
        last_line_width: f64,
        last_ended_hyphen: bool,
    }

    let inf_node = Node {
        cost: f64::INFINITY,
        lines: usize::MAX,
        prev_unit: 0,
        last_line_width: 0.0,
        last_ended_hyphen: false,
    };
    let mut dp = vec![inf_node; m + 1];
    dp[0] = Node {
        cost: 0.0,
        lines: 0,
        prev_unit: 0,
        last_line_width: w_cap,
        last_ended_hyphen: false,
    };

    for j in 1..=m {
        let is_para_end = j == m || units[j - 1].hard_break_after;
        let mut best = inf_node;

        for i in (0..j).rev() {
            let prev = dp[i];
            if !prev.cost.is_finite() || prev.lines >= max_lines {
                continue;
            }
            if pref.crosses_hard_break(i, j) {
                break;
            }
            let line_indent = f64::from(indent.line_indent(is_indent_scope_line(
                units,
                i,
                indent,
                first_unit_is_scope,
            )));
            let avail = (w_cap - line_indent).max(0.0);
            let content_w = pref.line_width(units, i, j);
            if content_w > avail + eps && j > i + 1 {
                // 仅当超出所有可能缩进下的最大行宽上界时提前剪枝，避免负缩进或 `hanging` 行漏检。
                if content_w > max_possible_avail + eps {
                    break;
                }
                continue;
            }

            let denom = avail.max(1.0);
            let ratio = ((avail - content_w).max(0.0) / denom).min(1.0);
            let ended_hyphen = units[j - 1].ends_with_hyphen && !is_para_end;

            let mut line_cost = if is_para_end {
                let mut c = 0.0;
                // 强烈惩罚孤儿/短尾末行（仅 1 词且不足 35% 宽，或整体不足 15% 宽）。
                if prev.lines > 0 && !units[i.saturating_sub(1)].hard_break_after {
                    let fill = (content_w / denom).clamp(0.0, 1.0);
                    if j - i == 1 && fill < 0.35 {
                        c += 500.0 * (1.0 - fill / 0.35);
                    } else if fill < 0.15 {
                        c += 180.0 * (1.0 - fill / 0.15);
                    }
                }
                c
            } else {
                // Knuth-Plass 二次参差罚分 + 相邻非末行平滑度罚分。
                let mut c = ratio * ratio * 100.0;
                if prev.lines > 0 && !units[i.saturating_sub(1)].hard_break_after {
                    let delta = ((content_w - prev.last_line_width) / denom).abs();
                    c += delta * delta * 15.0;
                }
                if ended_hyphen {
                    c += 40.0;
                    if prev.last_ended_hyphen {
                        c += 160.0;
                    }
                }
                c
            };
            // 对额外行数施加轻微成本，使相同视觉质量下优先保持更少或相等行数。
            line_cost += 0.5;

            let total_cost = prev.cost + line_cost;
            let total_lines = prev.lines + 1;
            if total_cost < best.cost
                || ((total_cost - best.cost).abs() < 1e-9 && total_lines < best.lines)
            {
                best = Node {
                    cost: total_cost,
                    lines: total_lines,
                    prev_unit: i,
                    last_line_width: content_w,
                    last_ended_hyphen: ended_hyphen,
                };
            }
        }
        dp[j] = best;
    }

    if !dp[m].cost.is_finite() || dp[m].lines > max_lines {
        return None;
    }

    let mut counts = Vec::with_capacity(dp[m].lines);
    let mut cur = m;
    while cur > 0 {
        let start = dp[cur].prev_unit;
        counts.push(pref.char_count(start, cur));
        cur = start;
    }
    counts.reverse();
    Some(counts)
}

/// 超长段落（`M > 512`）的 `pretty` 尾窗优化：保留前段贪心行不动，仅对最后 `PRETTY_TAIL_LINES` 行跑 DP。
fn solve_pretty_tail_dp(
    units: &[BreakUnit],
    greedy_line_ends: &[usize],
    display: &str,
    container_width: f32,
    indent: IndentSpec,
) -> Option<Vec<u32>> {
    let greedy_lines = greedy_line_ends.len();
    if greedy_lines <= PRETTY_TAIL_LINES {
        return None;
    }
    let prefix_line_count = greedy_lines - PRETTY_TAIL_LINES;
    let prefix_end_byte = greedy_line_ends[prefix_line_count - 1];
    let prefix_total_chars = display[..prefix_end_byte].chars().count() as u32;

    // 定位尾窗起始单元索引（按累计字符数精确匹配）。
    let mut acc_chars = 0u32;
    let mut tail_start_unit = None;
    for (idx, u) in units.iter().enumerate() {
        if acc_chars == prefix_total_chars {
            tail_start_unit = Some(idx);
            break;
        }
        acc_chars += u.char_len;
    }
    let tail_start = tail_start_unit?;
    let tail_units = &units[tail_start..];
    if tail_units.len() < 2 || tail_units.len() > MAX_PRETTY_FULL_UNITS {
        return None;
    }

    // 保留完整 `indent`（含 `hanging` 与 `each-line`），仅按尾窗首行前是否硬换行决定首行是否为缩进作用域行。
    let first_unit_is_scope =
        tail_start == 0 || (indent.flags.each_line() && units[tail_start - 1].hard_break_after);
    let tail_counts = solve_pretty_dp(
        tail_units,
        container_width,
        PRETTY_TAIL_LINES,
        indent,
        first_unit_is_scope,
    )?;

    let mut out = Vec::with_capacity(prefix_line_count + tail_counts.len());
    let mut prev_byte = 0usize;
    for &end_byte in &greedy_line_ends[..prefix_line_count] {
        out.push(display[prev_byte..end_byte].chars().count() as u32);
        prev_byte = end_byte;
    }
    out.extend(tail_counts);
    Some(out)
}

/// 将 DP 产出的逐行字符数无损提交回 `parley::Layout<()>`，并还原容器宽度供 `center`/`right`/`justify` 对齐。
fn commit_line_breaks(layout: &mut Layout<()>, line_chars: &[u32], container_width: f32) -> bool {
    let mut breaker = layout.break_lines();
    breaker.state_mut().set_layout_max_advance(container_width);
    breaker.state_mut().set_line_max_advance(container_width);
    for &chars in line_chars {
        if chars == 0 {
            return false;
        }
        if breaker.break_next_with_length(chars).is_none() {
            return false;
        }
        breaker.set_prior_line_width(container_width);
    }
    let done = breaker.is_done();
    breaker.finish();
    done
}

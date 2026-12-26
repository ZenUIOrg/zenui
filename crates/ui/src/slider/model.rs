//! 滑块纯数学模型（对齐 `@ui-sdk/core/slider/slider-values.ts`）：
//! 支持单值、范围与任意 N-thumb 的量化、夹取、最小间距、堆叠仲裁、键盘步进与百分比映射。

use zenui_view::{Key, Point};

/// 滑块范围与步进配置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderRange {
    /// 最小值。
    pub min: f64,
    /// 最大值（必须严格大于 `min` 且 `max - min` 为有限值）。
    pub max: f64,
    /// 单步增量（必须有限且严格大于 0）。
    pub step: f64,
    /// 大步增量（PageUp / PageDown / Shift+方向键；默认 `step * 10`）。
    pub large_step: f64,
    /// 相邻 thumb 之间保持的最小步数（默认 0，不允许交叉）。
    pub min_steps_between_thumbs: u32,
}

impl Default for SliderRange {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: 100.0,
            step: 1.0,
            large_step: 10.0,
            min_steps_between_thumbs: 0,
        }
    }
}

impl SliderRange {
    /// 校验范围参数是否合法。
    pub fn is_valid(&self) -> bool {
        self.min.is_finite()
            && self.max.is_finite()
            && self.max > self.min
            && (self.max - self.min).is_finite()
            && self.step.is_finite()
            && self.step > 0.0
            && self.large_step.is_finite()
            && self.large_step >= 0.0
    }

    /// 网格上不超过 `max` 的最大步进点（对齐 `@ui-sdk` `maxOnGrid`）。
    pub fn max_on_grid(&self) -> f64 {
        if !self.is_valid() {
            return if self.min.is_finite() {
                normalize_zero(self.min)
            } else {
                0.0
            };
        }
        let span = self.max - self.min;
        let raw_steps = span / self.step;
        if !raw_steps.is_finite() || raw_steps < 0.0 {
            return normalize_zero(self.min);
        }
        // 容忍二进制浮点除法的微小下溢（如 `(0.3 - 0.0) / 0.1 == 2.9999999999999996`）。
        let mut steps = (raw_steps + 1e-9).floor();
        let mut candidate =
            normalize_zero(round_to_grid_precision(self.min + steps * self.step, *self));
        if candidate > self.max && steps > 0.0 {
            steps -= 1.0;
            candidate =
                normalize_zero(round_to_grid_precision(self.min + steps * self.step, *self));
        }
        candidate.clamp(self.min, self.max)
    }

    /// 校验当前网格范围是否能容纳指定数量的 thumb（含 `min_steps_between_thumbs` 最小间距）。
    pub fn can_fit_thumbs(&self, count: usize) -> bool {
        if !self.is_valid() {
            return false;
        }
        if count <= 1 || self.min_steps_between_thumbs == 0 {
            return true;
        }
        let required = ((count - 1) as f64) * f64::from(self.min_steps_between_thumbs) * self.step;
        let available = self.max_on_grid() - self.min;
        required.is_finite() && required <= available + self.step * 1e-6
    }

    /// 将目标值对齐到步进网格并夹取到 `[min, max]`。
    pub fn snap(&self, raw: f64) -> f64 {
        if !self.is_valid() {
            return if self.min.is_finite() {
                normalize_zero(self.min)
            } else {
                0.0
            };
        }
        if !raw.is_finite() {
            return normalize_zero(round_to_grid_precision(self.min, *self));
        }
        let clamped = raw.clamp(self.min, self.max);
        let steps = ((clamped - self.min) / self.step).round();
        let snapped = round_to_grid_precision(self.min + steps * self.step, *self);
        let end = self.max_on_grid();
        let bounded = if snapped > end {
            // 若 raw 非常接近 max 且 max 不在网格上，停在网格终点，保持与键盘步进一致。
            end
        } else {
            snapped.clamp(self.min, end)
        };
        normalize_zero(round_to_grid_precision(bounded, *self))
    }
}

/// 规范化 `-0.0` → `0.0`，避免格式化与断言出现负零噪声。
pub(crate) fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// 按 `min` 与 `step` 的最大十进制小数位消除二进制浮点步进尾差（如 `0.1 * 3` 与 `min=0.25, step=0.5`）。
pub(crate) fn grid_decimals(range: SliderRange) -> u32 {
    step_decimals(range.step).max(step_decimals(range.min))
}

fn round_to_grid_precision(value: f64, range: SliderRange) -> f64 {
    let decimals = grid_decimals(range);
    if decimals == 0 {
        return value;
    }
    let scale = 10_f64.powi(decimals.min(10) as i32);
    let rounded = (value * scale).round() / scale;
    if rounded.is_finite() { rounded } else { value }
}

pub(crate) fn step_decimals(step: f64) -> u32 {
    if !step.is_finite() {
        return 0;
    }
    let abs = step.abs();
    if abs == 0.0 {
        return 0;
    }
    let s = format!("{abs}");
    if let Some((_, frac)) = s.split_once('.') {
        frac.trim_end_matches('0').len() as u32
    } else {
        0
    }
}

/// 计算第 `index` 个 thumb 允许的上下界（受相邻 thumb 与 `min_steps_between_thumbs` 约束）；
/// 当邻居间距小于最小步数间距而不可行时返回 `None`（绝不反转上界越过 `after`）。
fn try_bounds_between(
    before: Option<f64>,
    after: Option<f64>,
    range: SliderRange,
) -> Option<(f64, f64)> {
    if !range.is_valid() {
        return None;
    }
    let gap = f64::from(range.min_steps_between_thumbs) * range.step;
    let end = range.max_on_grid();
    let lower = normalize_zero(
        before
            .map_or(range.min, |b| round_to_grid_precision(b + gap, range))
            .clamp(range.min, end),
    );
    let upper = normalize_zero(
        after
            .map_or(end, |a| round_to_grid_precision(a - gap, range))
            .clamp(range.min, end),
    );
    (lower <= upper).then_some((lower, upper))
}

/// 计算第 `index` 个 thumb 允许的上下界（受相邻 thumb 与 `min_steps_between_thumbs` 约束）。
#[cfg(test)]
pub fn bounds_between(before: Option<f64>, after: Option<f64>, range: SliderRange) -> (f64, f64) {
    if let Some(bounds) = try_bounds_between(before, after, range) {
        return bounds;
    }
    let fallback = if range.min.is_finite() {
        normalize_zero(range.min)
    } else {
        0.0
    };
    (fallback, fallback)
}

/// 计算指定索引 thumb 的合法移动边界（确保 `min <= value <= max` 且永不越过相邻 thumb）。
pub fn thumb_bounds(values: &[f64], index: usize, range: SliderRange) -> (f64, f64) {
    if !range.is_valid() {
        let fallback = if range.min.is_finite() {
            normalize_zero(range.min)
        } else {
            0.0
        };
        return (fallback, fallback);
    }
    let current = values
        .get(index)
        .copied()
        .map_or_else(|| normalize_zero(range.min), |v| range.snap(v));
    let before = index.checked_sub(1).and_then(|i| values.get(i).copied());
    let after = values.get(index + 1).copied();
    try_bounds_between(before, after, range).unwrap_or((current, current))
}

/// 规范化外部值列表：夹取到 `[min, max]`、步进对齐、升序排列并按需推开满足 `min_steps_between_thumbs`；
/// 空列表补 `[min]`，非法范围安全退回有限零值不 panic。
pub fn normalize_values(values: &[f64], range: SliderRange) -> Vec<f64> {
    if !range.is_valid() {
        let fallback = if range.min.is_finite() {
            normalize_zero(range.min)
        } else {
            0.0
        };
        return vec![fallback; values.len().max(1)];
    }
    if values.is_empty() {
        return vec![normalize_zero(round_to_grid_precision(range.min, range))];
    }
    let mut out: Vec<f64> = values.iter().map(|&v| range.snap(v)).collect();
    out.sort_by(f64::total_cmp);
    if range.min_steps_between_thumbs > 0 && out.len() > 1 && range.can_fit_thumbs(out.len()) {
        let end = range.max_on_grid();
        let gap = f64::from(range.min_steps_between_thumbs) * range.step;
        for i in 1..out.len() {
            let min_i = round_to_grid_precision(out[i - 1] + gap, range);
            if out[i] < min_i {
                out[i] = normalize_zero(min_i.min(end));
            }
        }
        for i in (0..out.len() - 1).rev() {
            let max_i = round_to_grid_precision(out[i + 1] - gap, range);
            if out[i] > max_i {
                out[i] = normalize_zero(max_i.max(range.min));
            }
        }
        for i in 1..out.len() {
            let min_i = round_to_grid_precision(out[i - 1] + gap, range);
            if out[i] < min_i {
                out[i] = normalize_zero(min_i.min(end));
            }
        }
    }
    out
}

/// 将第 `index` 个 thumb 移动到 `target`（量化、夹在相邻边界内，永不交叉）。
/// 若值未变化返回 `None`。
pub fn move_thumb(
    values: &[f64],
    index: usize,
    target: f64,
    range: SliderRange,
) -> Option<Vec<f64>> {
    if !range.is_valid() {
        return None;
    }
    let &current = values.get(index)?;
    let (lower, upper) = thumb_bounds(values, index, range);
    let next = normalize_zero(range.snap(target).clamp(lower, upper));
    if (next - current).abs() <= f64::EPSILON * 16.0 && next == current {
        return None;
    }
    let mut result = values.to_vec();
    result[index] = next;
    Some(result)
}

/// 键盘步进目标值（支持 Arrow / Shift+Arrow / PageUp / PageDown / Home / End，RTL 互换左右）。
pub fn key_target(
    key: Key,
    shift: bool,
    vertical: bool,
    rtl: bool,
    values: &[f64],
    index: usize,
    range: SliderRange,
) -> Option<f64> {
    let &current = values.get(index)?;
    let (lower, upper) = thumb_bounds(values, index, range);
    let step = if shift { range.large_step } else { range.step };
    let delta = match key {
        Key::Home => return Some(lower),
        Key::End => return Some(upper),
        Key::PageUp => range.large_step,
        Key::PageDown => -range.large_step,
        Key::ArrowUp => step,
        Key::ArrowDown => -step,
        Key::ArrowRight => {
            if vertical {
                return None;
            } else if rtl {
                -step
            } else {
                step
            }
        }
        Key::ArrowLeft => {
            if vertical {
                return None;
            } else if rtl {
                step
            } else {
                -step
            }
        }
        _ => return None,
    };
    Some(range.snap(current + delta).clamp(lower, upper))
}

/// 指针按下时选择要拖动的 thumb（对齐 `@ui-sdk` `thumbForPress`）。
///
/// 若多个 thumb 重叠在同一值且恰好按在堆叠点上，返回 `(None, stack)`，由首次拖动方向决定。
pub fn thumb_for_press(values: &[f64], pressed: f64) -> (Option<usize>, Vec<usize>) {
    if values.is_empty() {
        return (None, Vec::new());
    }
    let mut nearest = 0usize;
    let mut best_dist = (values[0] - pressed).abs();
    for (i, &v) in values.iter().enumerate().skip(1) {
        let d = (v - pressed).abs();
        if d < best_dist {
            best_dist = d;
            nearest = i;
        }
    }
    let stack: Vec<usize> = values
        .iter()
        .enumerate()
        .filter_map(|(i, &v)| (v == values[nearest]).then_some(i))
        .collect();
    if stack.len() == 1 {
        return (Some(nearest), stack);
    }
    if pressed < values[nearest] {
        (Some(stack[0]), stack)
    } else if pressed > values[nearest] {
        (Some(*stack.last().unwrap()), stack)
    } else {
        (None, stack)
    }
}

/// 重叠堆叠的 thumb 按首次拖动方向决策：向小走取最左，向大走取最右。
pub fn thumb_for_direction(stack: &[usize], direction: f64) -> Option<usize> {
    if stack.is_empty() {
        return None;
    }
    if direction < 0.0 {
        Some(stack[0])
    } else {
        stack.last().copied()
    }
}

/// 值在 `[min, max]` 内的百分比位置（`0.0..=100.0`，精确到万分之一避免浮点抖动）。
pub fn percent_of(value: f64, range: SliderRange) -> f32 {
    if !range.min.is_finite()
        || !range.max.is_finite()
        || range.max <= range.min
        || !value.is_finite()
    {
        return 0.0;
    }
    let pct = ((value.clamp(range.min, range.max) - range.min) / (range.max - range.min)) * 100.0;
    let rounded = (pct * 1e4).round() / 1e4;
    normalize_zero(rounded) as f32
}

/// 将轨道本地或场景坐标映射为 `[0.0, 1.0]` 归一化比例（支持水平 LTR/RTL 与自底向上垂直）。
pub fn fraction_along(
    point: Point,
    origin: Point,
    size: (f32, f32),
    vertical: bool,
    rtl: bool,
) -> f64 {
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let frac = if vertical {
        if h <= 0.0 {
            return 0.0;
        }
        (f64::from(origin.y()) + h - f64::from(point.y())) / h
    } else {
        if w <= 0.0 {
            return 0.0;
        }
        if rtl {
            (f64::from(origin.x()) + w - f64::from(point.x())) / w
        } else {
            (f64::from(point.x()) - f64::from(origin.x())) / w
        }
    };
    if frac.is_finite() {
        frac.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// 归一化比例对应的未对齐连续值（用于按距离挑选最近 thumb）。
pub fn value_at(fraction: f64, range: SliderRange) -> f64 {
    range.min + fraction.clamp(0.0, 1.0) * (range.max - range.min)
}

/// 默认数值格式化（按步进与下限的最大小数位数输出，避免浮点噪声与小数下限被截断）。
pub fn format_default_value(value: f64, range: SliderRange) -> String {
    let v = normalize_zero(value);
    let decimals = grid_decimals(range) as usize;
    if decimals == 0 && v.fract().abs() < 1e-9 {
        format!("{:.0}", v)
    } else if decimals > 0 {
        format!("{v:.decimals$}")
    } else {
        format!("{v}")
    }
}

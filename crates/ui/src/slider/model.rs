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

    /// 网格上不超过 `max` 的最大步进数（按实际网格值校验，无固定绝对容差下溢）。
    pub(crate) fn max_grid_steps(&self) -> f64 {
        if !self.is_valid() {
            return 0.0;
        }
        let raw_steps = (self.max - self.min) / self.step;
        if raw_steps.is_infinite() && raw_steps.is_sign_positive() {
            return f64::INFINITY;
        }
        if !raw_steps.is_finite() || raw_steps <= 0.0 {
            return 0.0;
        }
        let mut k = raw_steps.floor();
        if k + 1.0 > k && self.grid_value(k + 1.0) <= self.max {
            k += 1.0;
        }
        while k > 0.0 && k - 1.0 < k && self.grid_value(k) > self.max {
            k -= 1.0;
        }
        k
    }

    /// 计算第 `steps` 个网格点的值（按 `min`/`step` 的精确小数位消除二进制浮点尾差）。
    pub(crate) fn grid_value(&self, steps: f64) -> f64 {
        normalize_zero(round_to_grid_precision(self.min + steps * self.step, *self))
    }

    fn step_index_of(&self, value: f64) -> f64 {
        let max_k = self.max_grid_steps();
        let end = self.max_on_grid();
        ((value.clamp(self.min, end) - self.min) / self.step)
            .round()
            .clamp(0.0, max_k)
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
        let k = self.max_grid_steps();
        if k + 1.0 == k {
            return normalize_zero(self.max);
        }
        normalize_zero(self.grid_value(k).clamp(self.min, self.max))
    }

    /// 校验当前网格范围是否能容纳指定数量的 thumb（含 `min_steps_between_thumbs` 最小间距）。
    pub fn can_fit_thumbs(&self, count: usize) -> bool {
        if !self.is_valid() {
            return false;
        }
        if count <= 1 || self.min_steps_between_thumbs == 0 {
            return true;
        }
        let required_steps = ((count - 1) as f64) * f64::from(self.min_steps_between_thumbs);
        required_steps.is_finite() && required_steps <= self.max_grid_steps()
    }

    /// 将目标值对齐到步进网格并夹取到 `[min, max_on_grid]`。
    pub fn snap(&self, raw: f64) -> f64 {
        if !self.is_valid() {
            return if self.min.is_finite() {
                normalize_zero(self.min)
            } else {
                0.0
            };
        }
        let end = self.max_on_grid();
        if !raw.is_finite() {
            return normalize_zero(if raw.is_infinite() && raw.is_sign_positive() {
                end
            } else {
                self.min
            });
        }
        let clamped = raw.clamp(self.min, end);
        let max_k = self.max_grid_steps();
        if max_k + 1.0 == max_k {
            return normalize_zero(clamped);
        }
        let k = ((clamped - self.min) / self.step).round().clamp(0.0, max_k);
        let candidate = self.grid_value(k);
        // 最终夹取始终在精度规整之后，确保任何合法配置永不产出 `< min` 或 `> end`。
        normalize_zero(candidate.clamp(self.min, end))
    }
}

/// 规范化 `-0.0` → `0.0`，避免格式化与断言出现负零噪声。
pub(crate) fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// 解析有限十进制数的小数位数；对非有限十进制分数（如 `1.0 / 3.0`，有效数字超过 12 位）
/// 返回 `None` 以避免错误截断。
pub(crate) fn decimal_places(v: f64) -> Option<u32> {
    if !v.is_finite() {
        return None;
    }
    let abs = v.abs();
    if abs == 0.0 {
        return Some(0);
    }
    let sci = format!("{abs:e}");
    let (mantissa, exp_str) = sci.split_once('e')?;
    let exp: i32 = exp_str.parse().ok()?;
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => (i, f.trim_end_matches('0')),
        None => (mantissa, ""),
    };
    let sig_digits = int_part.len() + frac_part.len();
    if sig_digits > 12 {
        return None;
    }
    let places = (frac_part.len() as i32) - exp;
    Some(places.max(0) as u32)
}

/// 按 `min` 与 `step` 的最大精确十进制小数位消除二进制浮点步进尾差；
/// 任一参数为非有限十进制数（如 `1.0 / 3.0`）时返回 `None`，保留原生 `f64` 精度。
pub(crate) fn grid_decimals(range: SliderRange) -> Option<u32> {
    Some(decimal_places(range.step)?.max(decimal_places(range.min)?))
}

fn round_to_grid_precision(value: f64, range: SliderRange) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let Some(decimals) = grid_decimals(range) else {
        return value;
    };
    if decimals == 0 {
        return value;
    }
    if decimals <= 22 {
        let scale = 10_f64.powi(decimals as i32);
        let scaled = value * scale;
        // 仅在 2^52 精确整数区间内做缩放舍入，避免大数值（如 1e9 step 0.1）乘法丢精度。
        if scaled.is_finite() && scaled.abs() <= 4_503_599_627_370_496.0 {
            let rounded = scaled.round() / scale;
            if rounded.is_finite() {
                return rounded;
            }
        }
        return value;
    }
    if decimals <= 308 {
        let d = decimals as usize;
        if let Ok(parsed) = format!("{value:.d$}").parse::<f64>()
            && parsed.is_finite()
        {
            return parsed;
        }
    }
    value
}

/// 计算相邻约束推导出的未夹取原始上下界（步骤索引域运算，零浮点累积漂移）。
fn raw_bounds_between(before: Option<f64>, after: Option<f64>, range: SliderRange) -> (f64, f64) {
    let end = range.max_on_grid();
    let max_k = range.max_grid_steps();
    let min_gap = f64::from(range.min_steps_between_thumbs);
    if max_k + 1.0 > max_k {
        let lower = before.map_or_else(
            || normalize_zero(range.min),
            |b| {
                let k = (range.step_index_of(b) + min_gap).clamp(0.0, max_k);
                normalize_zero(range.grid_value(k).clamp(range.min, end))
            },
        );
        let upper = after.map_or_else(
            || normalize_zero(end),
            |a| {
                let k = (range.step_index_of(a) - min_gap).clamp(0.0, max_k);
                normalize_zero(range.grid_value(k).clamp(range.min, end))
            },
        );
        (lower, upper)
    } else {
        let gap = min_gap * range.step;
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
        (lower, upper)
    }
}

/// 计算第 `index` 个 thumb 允许的上下界（受相邻 thumb 与 `min_steps_between_thumbs` 约束）；
/// 当邻居间距小于最小步数间距而不可行时返回 `None`（绝不反转上界越过 `after`）。
#[cfg(test)]
fn try_bounds_between(
    before: Option<f64>,
    after: Option<f64>,
    range: SliderRange,
) -> Option<(f64, f64)> {
    if !range.is_valid() {
        return None;
    }
    let (lower, upper) = raw_bounds_between(before, after, range);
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

/// 计算指定索引 thumb 的合法移动边界（始终保证 `min <= lower <= current <= upper <= max` 且永不交叉）。
pub fn thumb_bounds(values: &[f64], index: usize, range: SliderRange) -> (f64, f64) {
    if !range.is_valid() {
        let fallback = if range.min.is_finite() {
            normalize_zero(range.min)
        } else {
            0.0
        };
        return (fallback, fallback);
    }
    let end = range.max_on_grid();
    let current = values
        .get(index)
        .or_else(|| values.last())
        .copied()
        .map_or_else(|| normalize_zero(range.min), |v| range.snap(v));
    let before = index.checked_sub(1).and_then(|i| values.get(i).copied());
    let after = values.get(index + 1).copied();
    let (raw_lower, raw_upper) = raw_bounds_between(before, after, range);
    if raw_lower <= raw_upper && raw_lower <= current && current <= raw_upper {
        return (raw_lower, raw_upper);
    }
    // 不可行动态多值（超出 `can_fit_thumbs`）或瞬态收缩帧：保证 UIA RangeValue 不变量
    // `min <= lower <= current <= upper <= max` 且永不越过相邻 thumb。
    let neighbor_lo = before.map_or(range.min, |b| range.snap(b));
    let neighbor_hi = after.map_or(end, |a| range.snap(a));
    let lower = normalize_zero(
        raw_lower
            .min(current)
            .clamp(neighbor_lo.min(current), current),
    );
    let upper = normalize_zero(
        raw_upper
            .max(current)
            .clamp(current, neighbor_hi.max(current)),
    );
    (lower, upper)
}

/// 规范化外部值列表：夹取到 `[min, max_on_grid]`、步进对齐、升序排列并按需推开满足 `min_steps_between_thumbs`；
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
        return vec![normalize_zero(range.min)];
    }
    let mut out: Vec<f64> = values.iter().map(|&v| range.snap(v)).collect();
    out.sort_by(f64::total_cmp);
    if range.min_steps_between_thumbs > 0 && out.len() > 1 && range.can_fit_thumbs(out.len()) {
        let end = range.max_on_grid();
        let max_k = range.max_grid_steps();
        let min_gap = f64::from(range.min_steps_between_thumbs);
        if max_k + 1.0 > max_k {
            let mut steps: Vec<f64> = out.iter().map(|&v| range.step_index_of(v)).collect();
            for i in 1..steps.len() {
                let min_i = steps[i - 1] + min_gap;
                if steps[i] < min_i {
                    steps[i] = min_i.min(max_k);
                }
            }
            for i in (0..steps.len() - 1).rev() {
                let max_i = steps[i + 1] - min_gap;
                if steps[i] > max_i {
                    steps[i] = max_i.max(0.0);
                }
            }
            for i in 1..steps.len() {
                let min_i = steps[i - 1] + min_gap;
                if steps[i] < min_i {
                    steps[i] = min_i.min(max_k);
                }
            }
            out = steps
                .into_iter()
                .map(|k| normalize_zero(range.grid_value(k).clamp(range.min, end)))
                .collect();
        } else {
            let gap = min_gap * range.step;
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
    match grid_decimals(range) {
        Some(0) if v.fract().abs() < 1e-9 => format!("{v:.0}"),
        Some(d) if (1..=15).contains(&d) => {
            let prec = d as usize;
            format!("{v:.prec$}")
        }
        _ => format!("{v}"),
    }
}

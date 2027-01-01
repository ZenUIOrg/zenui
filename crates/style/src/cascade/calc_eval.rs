//! CSS Values 4 数值、单位与 `calc()` / `min()` / `max()` / `clamp()` / 数学函数求值器。
//!
//! 运算期使用 `f64` 保持完整 CSS 数学精度与量纲代数（支持 `px + %` 混合线性表达式、
//! 混合 `%`/`px` 的 `min()`/`max()`/`clamp()` 延迟节点与 `±infinity` / `NaN` 退化语义），
//! 落盘到 `ComputedStyle` 时再量化为定点整数。

use std::borrow::Cow;

use zenui_css_ir::value::{CalcExpr, CalcMathArg, CssValue, Unit};

use super::calc_eval_ops::{
    EXP_DEG, EXP_ZERO, HINT_PX, add_qty, combine_deferred_final_args, div_qty, eval_atan2_deferred,
    is_valid_category, is_valid_final_exps, linear_compound_to_deferred, linear_to_deferred,
    mul_qty, neg_qty, normalize_deferred_dims, normalize_final_qty, pct_unit_node, px_unit_node,
    scalar_compound_to_deferred, sub_qty,
};
use super::computed::{ComputedLineHeight, LineHeightExact};
#[cfg(feature = "runtime-css")]
use super::types::FixedMs;
use super::types::{
    DeferredMathNode, FixedPercent, FixedPx, LengthPercentage, MathF64, MathLengthId, RoundStrategy,
};

/// 计算元素当前用于 `lh` / `rlh` 单位换算的行高像素值（无字形度量时 `normal` 按 CSS Values 4 回退 `1.2em`）。
pub(crate) fn computed_line_height_px(
    lh: ComputedLineHeight,
    exact: Option<LineHeightExact>,
    font_size_px: f64,
) -> f64 {
    if let Some(ex) = exact {
        return match ex {
            LineHeightExact::Number(n) => (n.to_f64() * font_size_px).min(f64::from(f32::MAX)),
            LineHeightExact::Px(px) => px.to_f64(),
        };
    }
    match lh {
        ComputedLineHeight::Normal => font_size_px * 1.2,
        ComputedLineHeight::Number(f) => font_size_px * f.to_f64(),
        ComputedLineHeight::Px(px) => px.to_f64_px(),
    }
}

/// 数值与单位换算上下文。
#[derive(Clone, Copy, Debug)]
pub(crate) struct CalcContext {
    /// 内容 `rem` 使用的根字号像素值（已含系统 `text_scale`）。
    pub(crate) root_font_size_px: f64,
    /// 当前（或 `font-size` 求值时的父级）字号像素值。
    pub(crate) elem_font_size_px: f64,
    /// 根元素计算行高像素值（用于 `rlh`）。
    pub(crate) root_line_height_px: f64,
    /// 当前（或 `font-size` / `line-height` 求值时的父级）计算行高像素值（用于 `lh`）。
    pub(crate) elem_line_height_px: f64,
    /// 视口宽度（像素）。
    pub(crate) viewport_width_px: f64,
    /// 视口高度（像素）。
    pub(crate) viewport_height_px: f64,
    /// 最近查询容器的 inline 尺寸基数（CSS Containment 3 `cqw`/`cqh`/`cqi`/`cqb`/`cqmin`/`cqmax`；
    /// 在 `@media` 中取小视口宽度，在 `@container` 中取被查询容器自身的外层查询容器宽度，缺失时回退至小视口宽度）。
    pub(crate) container_width_px: Option<f64>,
    /// 最近 `size` 查询容器的 block 尺寸基数（无查询容器时回退为视口高度）。
    pub(crate) container_height_px: Option<f64>,
    /// `container_width_px` 是否来自无合格内联尺寸容器时的视口宽度回退。
    pub(crate) cq_w_is_viewport_fallback: bool,
    /// `container_height_px` 是否来自无合格块级尺寸容器时的视口高度回退。
    pub(crate) cq_h_is_viewport_fallback: bool,
    /// 是否向线程局部 [`super::viewport_deps::ViewportUseScope`] 登记本次求值读取的视口轴
    /// （解析/校验用虚拟上下文设为 `false`，避免污染真实级联依赖）。
    pub(crate) track_viewport_use: bool,
    /// 系统文本缩放倍数。
    pub(crate) text_scale: f64,
    /// 仅在求值 `font-size` 本身时为 `true`：只缩放绝对长度（`px`/`pt` 等），
    /// 不重复缩放已经含缩放的 `rem` / `em` / `%`。
    pub(crate) scale_absolute_lengths: bool,
    /// 若当前属性在计算值阶段百分比基数已知（如 `font-size` 对父字号、`line-height` 对本元素字号），
    /// 则在求值期直接将 `%` 折算为绝对像素，从而支持 `calc(50% + 2px)` / `min(50%, 10px)`。
    pub(crate) percent_basis_px: Option<f64>,
}

impl CalcContext {
    /// 构造指定百分比像素基数的派生上下文。
    pub(crate) const fn with_percent_basis(mut self, basis_px: f64) -> Self {
        self.percent_basis_px = Some(basis_px);
        self
    }
}

/// CSS Values 4 整数舍入与饱和：中点向 `+∞` 舍入，`NaN -> 0`，`±∞` 饱和至 `i32::MAX / i32::MIN`。
pub(crate) fn css_saturate_i32(n: f64) -> i32 {
    if n.is_nan() {
        0
    } else if n.is_infinite() {
        if n.is_sign_positive() {
            i32::MAX
        } else {
            i32::MIN
        }
    } else {
        let r = (n + 0.5).floor();
        r.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    }
}

/// CSS Values 4 有界数值钳制：`NaN` 视为 `0` 再钳制至 `[lo, hi]`（如 `[-90, 90]` 落至 `0`，`[1, 1000]` 落至 `1`）。
pub(crate) fn css_clamp_f64(n: f64, lo: f64, hi: f64) -> f64 {
    if n.is_nan() {
        0.0_f64.clamp(lo, hi)
    } else {
        n.clamp(lo, hi)
    }
}

/// CSS Values 4 非负无上界实数钳制：`NaN` / `-∞` 归零，`+∞` 与超 `f32::MAX` 有限数饱和至 `f32::MAX`。
pub(crate) fn css_clamp_non_neg_unbounded(n: f64) -> f64 {
    if n.is_nan() || n <= 0.0 {
        0.0
    } else {
        n.min(f64::from(f32::MAX))
    }
}

/// 将无单位弧度安全转换为角度：常规范围内直接 `r.to_degrees()` 保持 `sin(pi)==0` /
/// `cos(pi/2)==0` / `tan(pi/2)==+inf` 位精确，仅当 `|r| > 3.13e306` 导致乘法上溢至 `±inf` 时先对 `2π` 取模。
pub(crate) fn css_rad_to_deg_safe(r: f64) -> f64 {
    if !r.is_finite() {
        return r;
    }
    let deg = r.to_degrees();
    if deg.is_finite() {
        deg
    } else {
        r.rem_euclid(std::f64::consts::TAU).to_degrees()
    }
}

pub(crate) fn css_sin_deg(d: f64) -> f64 {
    if !d.is_finite() {
        return f64::NAN;
    }
    let rem = d.rem_euclid(360.0);
    if rem == 0.0 || rem == 180.0 || rem == 360.0 {
        0.0
    } else if rem == 90.0 {
        1.0
    } else if rem == 270.0 {
        -1.0
    } else if rem <= 45.0 {
        rem.to_radians().sin()
    } else if rem < 90.0 {
        (90.0 - rem).to_radians().cos()
    } else if rem <= 135.0 {
        (rem - 90.0).to_radians().cos()
    } else if rem < 180.0 {
        (180.0 - rem).to_radians().sin()
    } else if rem <= 225.0 {
        -((rem - 180.0).to_radians().sin())
    } else if rem < 270.0 {
        -((270.0 - rem).to_radians().cos())
    } else if rem <= 315.0 {
        -((rem - 270.0).to_radians().cos())
    } else {
        -((360.0 - rem).to_radians().sin())
    }
}

pub(crate) fn css_cos_deg(d: f64) -> f64 {
    if !d.is_finite() {
        return f64::NAN;
    }
    // 须先取模到 `[0, 360)` 再加 `90°`，避免 `|d| >= 2^50` 时 `d + 90.0` 因 ULP 吸收偏移导致相位丢失。
    css_sin_deg(d.rem_euclid(360.0) + 90.0)
}

pub(crate) fn css_tan_deg(d: f64) -> f64 {
    if !d.is_finite() {
        return f64::NAN;
    }
    let rem = d.rem_euclid(180.0);
    if rem == 0.0 || rem == 180.0 {
        0.0
    } else if rem == 45.0 {
        1.0
    } else if rem == 135.0 {
        -1.0
    } else if rem == 90.0 {
        let full = d.rem_euclid(360.0);
        if full == 270.0 {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        }
    } else if rem < 45.0 {
        rem.to_radians().tan()
    } else if rem < 90.0 {
        1.0 / (90.0 - rem).to_radians().tan()
    } else if rem < 135.0 {
        -1.0 / (rem - 90.0).to_radians().tan()
    } else {
        -((180.0 - rem).to_radians().tan())
    }
}

pub(crate) fn css_pow(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) {
        f64::NAN
    } else {
        a.powf(b)
    }
}

pub(crate) fn css_log(a: f64, base: Option<f64>) -> f64 {
    if let Some(b) = base {
        if a.is_nan() || b.is_nan() || a < 0.0 || b <= 0.0 || b == 1.0 {
            f64::NAN
        } else if b == 10.0 {
            a.log10()
        } else if b == 2.0 {
            a.log2()
        } else {
            a.log(b)
        }
    } else if a.is_nan() || a < 0.0 {
        f64::NAN
    } else {
        a.ln()
    }
}

/// CSS Values 4 `mod()` / `rem()` 浮点求值（精确处理 `0`、`-0`、`NaN` 与 `±∞`）。
pub(crate) fn css_mod_rem(is_rem: bool, a: f64, b: f64) -> f64 {
    if b == 0.0 || a.is_infinite() || a.is_nan() || b.is_nan() {
        f64::NAN
    } else if b.is_infinite() {
        if is_rem || a.is_sign_positive() == b.is_sign_positive() {
            a
        } else {
            f64::NAN
        }
    } else if is_rem {
        a % b
    } else {
        // 使用精确 IEEE 754 `fmod`（`a % b`）而非 `a - b * (a / b).floor()`，
        // 避免 `|a / b| >= 2^52` 的灾难性消去及 `|a / b| > f64::MAX` 的虚假 `±∞` 上溢。
        let r = a % b;
        if r == 0.0 {
            if b.is_sign_negative() { -0.0 } else { 0.0 }
        } else if (r < 0.0) != (b < 0.0) {
            r + b
        } else {
            r
        }
    }
}

/// CSS Values 4 `round()` 浮点求值（精确处理 `0`、`-0`、`NaN`、`±∞` 与正无穷向中点舍入）。
pub(crate) fn css_round(strategy: RoundStrategy, a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() || b == 0.0 || (a.is_infinite() && b.is_infinite()) {
        return f64::NAN;
    }
    if a.is_infinite() {
        return a;
    }
    if b.is_infinite() {
        return match strategy {
            RoundStrategy::Nearest | RoundStrategy::ToZero => {
                if a == 0.0 {
                    a
                } else if a.is_sign_positive() {
                    0.0
                } else {
                    -0.0
                }
            }
            RoundStrategy::Up => {
                if a > 0.0 {
                    f64::INFINITY
                } else if a == 0.0 {
                    a
                } else {
                    -0.0
                }
            }
            RoundStrategy::Down => {
                if a < 0.0 {
                    f64::NEG_INFINITY
                } else if a == 0.0 {
                    a
                } else {
                    0.0
                }
            }
        };
    }
    // 同样通过精确 `fmod`（`a % step`）直接求上下邻倍，避免 `a / step` 在大数与极小步长下失真或上溢。
    let step = b.abs();
    let r = a % step;
    if r == 0.0 {
        return a;
    }
    let res = if a >= 0.0 {
        let lower = a - r;
        let to_upper = step - r;
        let upper = a + to_upper;
        match strategy {
            RoundStrategy::Up => upper,
            RoundStrategy::Down | RoundStrategy::ToZero => lower,
            RoundStrategy::Nearest => {
                if to_upper <= r {
                    upper
                } else {
                    lower
                }
            }
        }
    } else {
        let rem_neg = -r;
        let to_lower = step - rem_neg;
        let upper = a + rem_neg;
        let lower = a - to_lower;
        match strategy {
            RoundStrategy::Up | RoundStrategy::ToZero => upper,
            RoundStrategy::Down => lower,
            RoundStrategy::Nearest => {
                if rem_neg <= to_lower {
                    upper
                } else {
                    lower
                }
            }
        }
    };
    if res == 0.0 && a.is_sign_negative() {
        -0.0
    } else {
        res
    }
}

/// CSS Values 4 `hypot()` 浮点求值：`NaN` 始终传染（与参数顺序无关），并对大有限值做防溢出归一化。
pub(crate) fn css_hypot(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut vals = Vec::new();
    let mut has_inf = false;
    let mut max_abs = 0.0_f64;
    for v in values {
        if v.is_nan() {
            return f64::NAN;
        }
        if v.is_infinite() {
            has_inf = true;
        } else {
            let av = v.abs();
            if av > max_abs {
                max_abs = av;
            }
            vals.push(av);
        }
    }
    if has_inf {
        return f64::INFINITY;
    }
    if max_abs == 0.0 {
        return 0.0;
    }
    let sum_sq: f64 = vals
        .into_iter()
        .map(|v| {
            let r = v / max_abs;
            r * r
        })
        .sum();
    max_abs * sum_sq.sqrt()
}

/// 量纲求值结果。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EvalQty {
    /// 无单位实数。
    Number(f64),
    /// 依赖百分比基数的延迟无单位数（如 `sign(10% - 50px)` 或 `10% / 20px`）。
    DeferredNumber(DeferredMathNode),
    /// 绝对像素长度。
    Px(f64),
    /// 纯百分比（`50.0` 表示 `50%`）。
    Percent(f64),
    /// 无法在 resolve 期消去百分比的线性组合 `pct% + px`。
    PxPercent { px: f64, pct: f64 },
    /// 混合 `%` 与 `px` 的非线性延迟数学表达式（如 `min(100%, 600px)`、`clamp(10px, 50%, 100px)`）。
    DeferredMath(DeferredMathNode),
    /// 角度（度）。
    Deg(f64),
    /// 时长（毫秒）。
    Ms(f64),
    /// 分辨率（`dppx`，`1dppx = 1x = 96dpi`）。
    Dppx(f64),
    /// 频率（赫兹，`1khz = 1000hz`）。
    Hz(f64),
    /// 中间复合标量量纲（如 `10px * 10px`、`1 / 2px`、`50% * 2px`），指数顺序 `[Px, Deg, Ms, Hz, Dppx, Pct]`。
    Compound { value: f64, exps: [i16; 6] },
    /// 带线性 `px + %` 组合的中间复合量纲（如 `(10px + 50%) * 2px`）。
    LinearCompound { px: f64, pct: f64, exps: [i16; 6] },
    /// 带非线性延迟节点的中间复合量纲（携带 CSS Values 4 `percent_hint`，如 `min(10px, 50%) * 50%`）。
    DeferredCompound {
        node: DeferredMathNode,
        exps: [i16; 6],
        percent_hint: Option<u8>,
    },
}

impl EvalQty {
    pub(crate) fn to_deferred_node(&self) -> Option<DeferredMathNode> {
        match self {
            Self::Number(n) => Some(DeferredMathNode::Number(MathF64::from_f64(*n))),
            Self::DeferredNumber(node) => Some(node.clone()),
            Self::Px(px) => Some(px_unit_node(*px)),
            Self::Percent(pct) => Some(pct_unit_node(*pct)),
            Self::PxPercent { px, pct } => Some(linear_to_deferred(*px, *pct)),
            Self::DeferredMath(node) => Some(node.clone()),
            Self::Compound { value, exps }
                if exps[1..5] == [0; 4]
                    && (exps[0].checked_add(exps[5]) == Some(1)
                        || exps[0].checked_add(exps[5]) == Some(0)) =>
            {
                scalar_compound_to_deferred(*value, exps[0], exps[5])
            }
            Self::DeferredCompound {
                node,
                exps,
                percent_hint,
            } if exps[1..5] == [0; 4]
                && matches!(percent_hint, None | Some(0))
                && (exps[0].checked_add(exps[5]) == Some(1)
                    || exps[0].checked_add(exps[5]) == Some(0)) =>
            {
                Some(node.clone())
            }
            _ => None,
        }
    }

    /// 无副作用判定当前规约结果是否为合法 `<length-percentage>`（绝不写入全局 `MATH_LENGTHS` 驻留池）。
    pub(crate) const fn is_length_percentage(&self) -> bool {
        matches!(
            self,
            Self::Px(_) | Self::Percent(_) | Self::PxPercent { .. } | Self::DeferredMath(_)
        )
    }

    pub(crate) fn to_px(&self) -> Option<f64> {
        match *self {
            Self::Px(px) => Some(px),
            _ => None,
        }
    }

    pub(crate) fn to_number(&self) -> Option<f64> {
        match *self {
            Self::Number(v) => Some(v),
            _ => None,
        }
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn to_deg(&self) -> Option<f64> {
        match *self {
            Self::Deg(d) => Some(d),
            _ => None,
        }
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn to_ms(&self) -> Option<FixedMs> {
        match *self {
            Self::Ms(ms) => Some(FixedMs::from_f64_ms(ms)),
            _ => None,
        }
    }

    pub(crate) fn to_dppx(&self) -> Option<f64> {
        match *self {
            Self::Dppx(dppx) => Some(dppx),
            _ => None,
        }
    }

    pub(super) fn is_length_percentage_like(&self) -> bool {
        match self {
            Self::Px(_) | Self::Percent(_) | Self::PxPercent { .. } | Self::DeferredMath(_) => true,
            Self::Compound { exps, .. } => {
                exps[1..5] == [0; 4] && exps[0].checked_add(exps[5]) == Some(1)
            }
            Self::DeferredCompound {
                exps, percent_hint, ..
            } => {
                exps[1..5] == [0; 4]
                    && matches!(percent_hint, None | Some(0))
                    && exps[0].checked_add(exps[5]) == Some(1)
            }
            _ => false,
        }
    }

    pub(crate) fn is_number_like(&self) -> bool {
        match self {
            Self::Number(_) | Self::DeferredNumber(_) => true,
            Self::Compound { exps, .. } => {
                exps[1..5] == [0; 4] && exps[0].checked_add(exps[5]) == Some(0)
            }
            Self::DeferredCompound {
                exps, percent_hint, ..
            } => {
                exps[1..5] == [0; 4]
                    && matches!(percent_hint, None | Some(0))
                    && exps[0].checked_add(exps[5]) == Some(0)
            }
            _ => false,
        }
    }
}

/// 将 `<length>` 值求值为像素（允许裸字面量 `0`，严格拒绝无量纲 `calc(0)`）。
pub(crate) fn eval_length_px(value: &CssValue, ctx: &CalcContext) -> Option<f64> {
    if matches!(value, CssValue::Number(n) if *n == 0.0) {
        return Some(0.0);
    }
    eval_css_qty(value, ctx)?.to_px()
}

/// CSS `<angle>` 计算值绝对度数上限（与 Blink `((1u64 << 53) as f64) / PI` 一致，格式化为 `2.86708e+15deg`）。
pub(crate) const MAX_CSS_DEG_VALUE: f64 = ((1u64 << 53) as f64) / std::f64::consts::PI;

/// 钳制 CSS `<angle>` 计算值为有限度数（`NaN -> 0.0`，`±infinity`/超大值夹紧至 `±MAX_CSS_DEG_VALUE`）。
pub(crate) fn clamp_css_angle_deg(deg: f64) -> f64 {
    if deg.is_nan() {
        0.0
    } else {
        deg.clamp(-MAX_CSS_DEG_VALUE, MAX_CSS_DEG_VALUE)
    }
}

/// 将 `<angle>` 值求值为全精度 `f64` 度数（供计算值文本序列化；仅 `allow_unitless_zero` 为真时允许裸字面量 `0`，始终拒绝 `calc(0)`）。
pub(crate) fn eval_angle_deg_f64(
    value: &CssValue,
    ctx: &CalcContext,
    allow_unitless_zero: bool,
) -> Option<f64> {
    if allow_unitless_zero && matches!(value, CssValue::Number(n) if *n == 0.0) {
        return Some(0.0);
    }
    match eval_css_qty(value, ctx)? {
        EvalQty::Deg(d) => Some(clamp_css_angle_deg(d)),
        _ => None,
    }
}

/// 将任意标量或 `calc()` [`CssValue`] 求值为 [`EvalQty`]。
pub(crate) fn eval_css_qty(value: &CssValue, ctx: &CalcContext) -> Option<EvalQty> {
    match value {
        CssValue::Number(v) => Some(EvalQty::Number(*v)),
        CssValue::Percentage(p) => Some(eval_percentage(*p, ctx)),
        CssValue::Dimension { value: v, unit } => eval_dimension(*v, unit, ctx),
        CssValue::Calc(expr) => normalize_final_qty(eval_calc_expr_inner(expr, ctx, false, 0)?),
        _ => None,
    }
}

/// 按 CSS Values 4 `<angle-percentage>` 语义求值（用于 `conic-gradient` 色标与提示）：
/// 纯百分比保持 `EvalQty::Percent`；混合角度与百分比的 `calc()` 按 `100% = 360deg` 折叠为 `EvalQty::Deg`。
pub(crate) fn eval_angle_percentage_qty(value: &CssValue, ctx: &CalcContext) -> Option<EvalQty> {
    if matches!(value, CssValue::Number(n) if *n == 0.0) {
        return Some(EvalQty::Deg(0.0));
    }
    if let Some(q) = eval_css_qty(value, ctx)
        && matches!(q, EvalQty::Deg(_) | EvalQty::Percent(_))
    {
        return Some(q);
    }
    if let CssValue::Calc(expr) = value
        && let Some(EvalQty::Deg(d)) = eval_calc_expr_inner(expr, ctx, true, 0)
    {
        return Some(EvalQty::Deg(d));
    }
    None
}

/// 递归求值 CSS Values 4 数学表达式树（带显式递归深度上限保护，防止极端表达式溢出调用栈）。
pub(crate) fn eval_calc_expr(expr: &CalcExpr, ctx: &CalcContext) -> Option<EvalQty> {
    normalize_final_qty(eval_calc_expr_inner(expr, ctx, false, 0)?)
}

const MAX_CALC_EVAL_DEPTH: usize = 128;

fn eval_calc_expr_inner(
    expr: &CalcExpr,
    ctx: &CalcContext,
    percent_as_deg: bool,
    depth: usize,
) -> Option<EvalQty> {
    if depth > MAX_CALC_EVAL_DEPTH {
        return None;
    }
    let next_depth = depth + 1;
    match expr {
        CalcExpr::Number(v) => Some(EvalQty::Number(*v)),
        CalcExpr::Const(c) => Some(EvalQty::Number(c.value())),
        CalcExpr::Percentage(p) => {
            if percent_as_deg {
                Some(EvalQty::Deg(*p * 3.6))
            } else {
                Some(eval_percentage(*p, ctx))
            }
        }
        CalcExpr::Dimension { value, unit } => eval_dimension(*value, unit, ctx),
        CalcExpr::Var { .. } | CalcExpr::SizeKeyword => None,
        CalcExpr::Neg(inner) => Some(neg_qty(eval_calc_expr_inner(
            inner,
            ctx,
            percent_as_deg,
            next_depth,
        )?)),
        CalcExpr::Add(a, b) => add_qty(
            eval_calc_expr_inner(a, ctx, percent_as_deg, next_depth)?,
            eval_calc_expr_inner(b, ctx, percent_as_deg, next_depth)?,
        ),
        CalcExpr::Sub(a, b) => sub_qty(
            eval_calc_expr_inner(a, ctx, percent_as_deg, next_depth)?,
            eval_calc_expr_inner(b, ctx, percent_as_deg, next_depth)?,
        ),
        CalcExpr::Mul(a, b) => mul_qty(
            eval_calc_expr_inner(a, ctx, percent_as_deg, next_depth)?,
            eval_calc_expr_inner(b, ctx, percent_as_deg, next_depth)?,
        ),
        CalcExpr::Div(a, b) => div_qty(
            eval_calc_expr_inner(a, ctx, percent_as_deg, next_depth)?,
            eval_calc_expr_inner(b, ctx, percent_as_deg, next_depth)?,
        ),
        CalcExpr::Min(items) => eval_minmax(items, ctx, true, percent_as_deg, next_depth),
        CalcExpr::Max(items) => eval_minmax(items, ctx, false, percent_as_deg, next_depth),
        CalcExpr::Clamp(min_e, pref_e, max_e) => {
            let min_v = eval_calc_expr_inner(min_e, ctx, percent_as_deg, next_depth)?;
            let pref_v = eval_calc_expr_inner(pref_e, ctx, percent_as_deg, next_depth)?;
            let max_v = eval_calc_expr_inner(max_e, ctx, percent_as_deg, next_depth)?;
            clamp_qty(min_v, pref_v, max_v)
        }
        CalcExpr::MathFn { name, args } => {
            eval_math_fn(name, args, ctx, percent_as_deg, next_depth)
        }
    }
}

fn eval_percentage(pct: f64, ctx: &CalcContext) -> EvalQty {
    if let Some(basis) = ctx.percent_basis_px {
        EvalQty::Px(pct * (basis / 100.0))
    } else {
        EvalQty::Percent(pct)
    }
}

fn eval_dimension(value: f64, unit: &Unit, ctx: &CalcContext) -> Option<EvalQty> {
    let abs_scale = if ctx.scale_absolute_lengths {
        ctx.text_scale
    } else {
        1.0
    };
    match unit {
        Unit::Px => Some(EvalQty::Px(value * abs_scale)),
        Unit::Pt => Some(EvalQty::Px(value * (96.0 / 72.0) * abs_scale)),
        Unit::Rem => Some(EvalQty::Px(value * ctx.root_font_size_px)),
        Unit::Em => Some(EvalQty::Px(value * ctx.elem_font_size_px)),
        Unit::Vw | Unit::Dvw | Unit::Svw | Unit::Lvw => {
            if ctx.track_viewport_use {
                super::viewport_deps::record_viewport_use(
                    super::viewport_deps::ViewportUseFlags::WIDTH,
                );
            }
            Some(EvalQty::Px(value * (ctx.viewport_width_px / 100.0)))
        }
        Unit::Vh | Unit::Dvh | Unit::Svh | Unit::Lvh => {
            if ctx.track_viewport_use {
                super::viewport_deps::record_viewport_use(
                    super::viewport_deps::ViewportUseFlags::HEIGHT,
                );
            }
            Some(EvalQty::Px(value * (ctx.viewport_height_px / 100.0)))
        }
        Unit::Cqw | Unit::Cqi => ctx.container_width_px.map(|w| {
            if ctx.track_viewport_use {
                let mut flags = super::viewport_deps::ViewportUseFlags::CONTAINER_UNIT;
                if ctx.cq_w_is_viewport_fallback {
                    flags |= super::viewport_deps::ViewportUseFlags::WIDTH;
                }
                super::viewport_deps::record_viewport_use(flags);
            }
            EvalQty::Px(value * (w / 100.0))
        }),
        Unit::Cqh | Unit::Cqb => ctx.container_height_px.map(|h| {
            if ctx.track_viewport_use {
                let mut flags = super::viewport_deps::ViewportUseFlags::CONTAINER_UNIT;
                if ctx.cq_h_is_viewport_fallback {
                    flags |= super::viewport_deps::ViewportUseFlags::HEIGHT;
                }
                super::viewport_deps::record_viewport_use(flags);
            }
            EvalQty::Px(value * (h / 100.0))
        }),
        Unit::Cqmin => ctx
            .container_width_px
            .zip(ctx.container_height_px)
            .map(|(w, h)| {
                if ctx.track_viewport_use {
                    let mut flags = super::viewport_deps::ViewportUseFlags::CONTAINER_UNIT;
                    if ctx.cq_w_is_viewport_fallback {
                        flags |= super::viewport_deps::ViewportUseFlags::WIDTH;
                    }
                    if ctx.cq_h_is_viewport_fallback {
                        flags |= super::viewport_deps::ViewportUseFlags::HEIGHT;
                    }
                    super::viewport_deps::record_viewport_use(flags);
                }
                EvalQty::Px(value * (w.min(h) / 100.0))
            }),
        Unit::Cqmax => ctx
            .container_width_px
            .zip(ctx.container_height_px)
            .map(|(w, h)| {
                if ctx.track_viewport_use {
                    let mut flags = super::viewport_deps::ViewportUseFlags::CONTAINER_UNIT;
                    if ctx.cq_w_is_viewport_fallback {
                        flags |= super::viewport_deps::ViewportUseFlags::WIDTH;
                    }
                    if ctx.cq_h_is_viewport_fallback {
                        flags |= super::viewport_deps::ViewportUseFlags::HEIGHT;
                    }
                    super::viewport_deps::record_viewport_use(flags);
                }
                EvalQty::Px(value * (w.max(h) / 100.0))
            }),
        // 无头纯 Rust 样式引擎不依赖字体光栅化与字形表；按 CSS Values & Units Level 4
        // 字体度量不可用时的确定性回退比例求值（ch/ex = 0.5em、cap = 0.7em、ic = 1em），
        // 保证跨平台确定性与零字体子系统耦合。
        Unit::Ch => Some(EvalQty::Px(value * ctx.elem_font_size_px * 0.5)),
        Unit::Ex => Some(EvalQty::Px(value * ctx.elem_font_size_px * 0.5)),
        Unit::Cap => Some(EvalQty::Px(value * ctx.elem_font_size_px * 0.7)),
        Unit::Ic => Some(EvalQty::Px(value * ctx.elem_font_size_px)),
        Unit::Lh => Some(EvalQty::Px(value * ctx.elem_line_height_px)),
        Unit::Rlh => Some(EvalQty::Px(value * ctx.root_line_height_px)),
        Unit::Deg => Some(EvalQty::Deg(value)),
        Unit::Rad => Some(EvalQty::Deg(value.to_degrees())),
        Unit::Turn => Some(EvalQty::Deg(value * 360.0)),
        Unit::Grad => Some(EvalQty::Deg(value * 0.9)),
        Unit::Ms => Some(EvalQty::Ms(value)),
        Unit::S => Some(EvalQty::Ms(value * 1000.0)),
        Unit::Other(u) => match u.to_ascii_lowercase().as_str() {
            "rex" | "rch" => Some(EvalQty::Px(value * ctx.root_font_size_px * 0.5)),
            "rcap" => Some(EvalQty::Px(value * ctx.root_font_size_px * 0.7)),
            "ric" => Some(EvalQty::Px(value * ctx.root_font_size_px)),
            "in" => Some(EvalQty::Px(value * 96.0 * abs_scale)),
            "cm" => Some(EvalQty::Px(value * (96.0 / 2.54) * abs_scale)),
            "mm" => Some(EvalQty::Px(value * (96.0 / 25.4) * abs_scale)),
            "pc" => Some(EvalQty::Px(value * 16.0 * abs_scale)),
            "q" => Some(EvalQty::Px(value * (96.0 / 101.6) * abs_scale)),
            "vmin" | "svmin" | "lvmin" | "dvmin" => {
                if ctx.track_viewport_use {
                    super::viewport_deps::record_viewport_use(
                        super::viewport_deps::ViewportUseFlags::WIDTH
                            | super::viewport_deps::ViewportUseFlags::HEIGHT,
                    );
                }
                Some(EvalQty::Px(
                    value * (ctx.viewport_width_px.min(ctx.viewport_height_px) / 100.0),
                ))
            }
            "vmax" | "svmax" | "lvmax" | "dvmax" => {
                if ctx.track_viewport_use {
                    super::viewport_deps::record_viewport_use(
                        super::viewport_deps::ViewportUseFlags::WIDTH
                            | super::viewport_deps::ViewportUseFlags::HEIGHT,
                    );
                }
                Some(EvalQty::Px(
                    value * (ctx.viewport_width_px.max(ctx.viewport_height_px) / 100.0),
                ))
            }
            "vi" | "svi" | "lvi" | "dvi" => {
                if ctx.track_viewport_use {
                    super::viewport_deps::record_viewport_use(
                        super::viewport_deps::ViewportUseFlags::WIDTH,
                    );
                }
                Some(EvalQty::Px(value * (ctx.viewport_width_px / 100.0)))
            }
            "vb" | "svb" | "lvb" | "dvb" => {
                if ctx.track_viewport_use {
                    super::viewport_deps::record_viewport_use(
                        super::viewport_deps::ViewportUseFlags::HEIGHT,
                    );
                }
                Some(EvalQty::Px(value * (ctx.viewport_height_px / 100.0)))
            }
            "dppx" | "x" => Some(EvalQty::Dppx(value)),
            "dpi" => Some(EvalQty::Dppx(value / 96.0)),
            "dpcm" => Some(EvalQty::Dppx(value * (2.54 / 96.0))),
            "hz" => Some(EvalQty::Hz(value)),
            "khz" => Some(EvalQty::Hz(value * 1000.0)),
            _ => None,
        },
        _ => None,
    }
}

fn eval_minmax(
    items: &[CalcExpr],
    ctx: &CalcContext,
    is_min: bool,
    percent_as_deg: bool,
    depth: usize,
) -> Option<EvalQty> {
    if items.is_empty() {
        return None;
    }
    let mut vals = Vec::with_capacity(items.len());
    for item in items {
        vals.push(eval_calc_expr_inner(item, ctx, percent_as_deg, depth)?);
    }
    // 若所有项属于同一标量维度，直接折叠求值。
    let first = &vals[0];
    if let Some(mut best) = qty_scalar(first)
        && vals.iter().all(|v| same_unit_pair(first, v).is_some())
    {
        for v in &vals[1..] {
            let (_, x) = same_unit_pair(first, v)?;
            best = if is_min {
                f64_min_css(best, x)
            } else {
                f64_max_css(best, x)
            };
        }
        return Some(replace_scalar(first, best));
    }
    // 混合延迟无单位数：数学函数返回无量纲 `<number>` 时清空 `percent_hint`。
    if vals.iter().all(EvalQty::is_number_like) {
        let mut nodes = Vec::with_capacity(vals.len());
        for v in vals {
            nodes.push(v.to_deferred_node()?);
        }
        return Some(EvalQty::DeferredNumber(if is_min {
            DeferredMathNode::Min(nodes)
        } else {
            DeferredMathNode::Max(nodes)
        }));
    }
    let (nodes, exps, hint) = combine_deferred_final_args(&vals)?;
    let node = if is_min {
        DeferredMathNode::Min(nodes)
    } else {
        DeferredMathNode::Max(nodes)
    };
    EvalQty::from_deferred_compound(node, exps, hint)
}

fn clamp_qty(min_v: EvalQty, pref_v: EvalQty, max_v: EvalQty) -> Option<EvalQty> {
    if let (Some((lo, v)), Some((_, hi))) = (
        same_unit_pair(&min_v, &pref_v),
        same_unit_pair(&min_v, &max_v),
    ) {
        return Some(replace_scalar(&min_v, f64_max_css(lo, f64_min_css(v, hi))));
    }
    if min_v.is_number_like() && pref_v.is_number_like() && max_v.is_number_like() {
        return Some(EvalQty::DeferredNumber(DeferredMathNode::Clamp(
            Box::new(min_v.to_deferred_node()?),
            Box::new(pref_v.to_deferred_node()?),
            Box::new(max_v.to_deferred_node()?),
        )));
    }
    let (nodes, exps, hint) = combine_deferred_final_args(&[min_v, pref_v, max_v])?;
    let mut iter = nodes.into_iter();
    let node = DeferredMathNode::Clamp(
        Box::new(iter.next()?),
        Box::new(iter.next()?),
        Box::new(iter.next()?),
    );
    EvalQty::from_deferred_compound(node, exps, hint)
}

pub(crate) fn f64_min_css(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() || b.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else if a < b {
        a
    } else {
        b
    }
}

pub(crate) fn f64_max_css(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_positive() || b.is_sign_positive() {
            0.0
        } else {
            -0.0
        }
    } else if a > b {
        a
    } else {
        b
    }
}

fn eval_math_fn(
    name: &str,
    args: &[CalcMathArg],
    ctx: &CalcContext,
    percent_as_deg: bool,
    depth: usize,
) -> Option<EvalQty> {
    let expr_arg = |idx: usize| -> Option<EvalQty> {
        match args.get(idx)? {
            CalcMathArg::Expr(e) => eval_calc_expr_inner(e, ctx, percent_as_deg, depth),
            CalcMathArg::Keyword(_) => None,
        }
    };
    let angle_deg = |q: &EvalQty| -> Option<f64> {
        match q {
            EvalQty::Number(r) => Some(css_rad_to_deg_safe(*r)),
            EvalQty::Deg(d) => Some(*d),
            _ => None,
        }
    };
    match name {
        "abs" => {
            let v = expr_arg(0)?;
            Some(match v {
                EvalQty::Number(x) => EvalQty::Number(x.abs()),
                EvalQty::DeferredNumber(node) => {
                    EvalQty::DeferredNumber(DeferredMathNode::Abs(Box::new(node)))
                }
                EvalQty::Px(x) => EvalQty::Px(x.abs()),
                EvalQty::Percent(x) => EvalQty::Percent(x.abs()),
                EvalQty::Deg(x) => EvalQty::Deg(x.abs()),
                EvalQty::Ms(x) => EvalQty::Ms(x.abs()),
                EvalQty::Dppx(x) => EvalQty::Dppx(x.abs()),
                EvalQty::Hz(x) => EvalQty::Hz(x.abs()),
                EvalQty::PxPercent { .. } | EvalQty::DeferredMath(_) => {
                    EvalQty::DeferredMath(DeferredMathNode::Abs(Box::new(v.to_deferred_node()?)))
                }
                EvalQty::Compound { value, exps } => {
                    if v.is_length_percentage_like() {
                        EvalQty::DeferredMath(DeferredMathNode::Abs(Box::new(
                            v.to_deferred_node()?,
                        )))
                    } else if v.is_number_like() {
                        EvalQty::DeferredNumber(DeferredMathNode::Abs(Box::new(
                            v.to_deferred_node()?,
                        )))
                    } else if is_valid_final_exps(exps) {
                        EvalQty::Compound {
                            value: value.abs(),
                            exps,
                        }
                    } else {
                        return None;
                    }
                }
                EvalQty::LinearCompound { px, pct, exps } => {
                    if !is_valid_final_exps(exps) {
                        return None;
                    }
                    let node = linear_compound_to_deferred(px, pct, exps[0])?;
                    let hint = if exps == EXP_ZERO { None } else { HINT_PX };
                    EvalQty::from_deferred_compound(
                        DeferredMathNode::Abs(Box::new(node)),
                        exps,
                        hint,
                    )?
                }
                EvalQty::DeferredCompound {
                    node,
                    exps,
                    percent_hint,
                } => {
                    let (exps, percent_hint) = normalize_deferred_dims(exps, percent_hint)?;
                    if !is_valid_final_exps(exps) || !is_valid_category(exps, percent_hint) {
                        return None;
                    }
                    let hint = if exps == EXP_ZERO { None } else { percent_hint };
                    EvalQty::from_deferred_compound(
                        DeferredMathNode::Abs(Box::new(node)),
                        exps,
                        hint,
                    )?
                }
            })
        }
        "sign" => {
            let v = expr_arg(0)?;
            if let Some(x) = qty_scalar(&v) {
                let s = if x.is_nan() {
                    f64::NAN
                } else if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    x
                };
                Some(EvalQty::Number(s))
            } else if let Some(node) = v.to_deferred_node() {
                Some(EvalQty::DeferredNumber(DeferredMathNode::Sign(Box::new(
                    node,
                ))))
            } else {
                let (node, exps, hint) = v.to_deferred_with_dims()?;
                let (exps, hint) = normalize_deferred_dims(exps, hint)?;
                if !is_valid_final_exps(exps) || !is_valid_category(exps, hint) {
                    return None;
                }
                Some(EvalQty::DeferredNumber(DeferredMathNode::Sign(Box::new(
                    node,
                ))))
            }
        }
        "sin" | "cos" | "tan" => {
            let arg = expr_arg(0)?;
            if let Some(d) = angle_deg(&arg) {
                let res = match name {
                    "sin" => css_sin_deg(d),
                    "cos" => css_cos_deg(d),
                    _ => css_tan_deg(d),
                };
                return Some(EvalQty::Number(res));
            }
            let (node, is_deg) = if arg.is_number_like() {
                (arg.to_deferred_node()?, false)
            } else if let EvalQty::DeferredCompound {
                node,
                exps,
                percent_hint: None,
            } = arg
                && exps == EXP_DEG
            {
                (node, true)
            } else {
                return None;
            };
            let deferred = match name {
                "sin" => DeferredMathNode::Sin {
                    arg: Box::new(node),
                    is_deg,
                },
                "cos" => DeferredMathNode::Cos {
                    arg: Box::new(node),
                    is_deg,
                },
                _ => DeferredMathNode::Tan {
                    arg: Box::new(node),
                    is_deg,
                },
            };
            Some(EvalQty::DeferredNumber(deferred))
        }
        "asin" | "acos" | "atan" => {
            let arg = expr_arg(0)?;
            if let Some(n) = arg.to_number() {
                let d = match name {
                    "asin" => n.asin().to_degrees(),
                    "acos" => n.acos().to_degrees(),
                    _ => n.atan().to_degrees(),
                };
                return Some(EvalQty::Deg(d));
            }
            if !arg.is_number_like() {
                return None;
            }
            let inner = Box::new(arg.to_deferred_node()?);
            let node = match name {
                "asin" => DeferredMathNode::Asin(inner),
                "acos" => DeferredMathNode::Acos(inner),
                _ => DeferredMathNode::Atan(inner),
            };
            Some(EvalQty::DeferredCompound {
                node,
                exps: EXP_DEG,
                percent_hint: None,
            })
        }
        "atan2" => {
            let lhs = expr_arg(0)?;
            let rhs = expr_arg(1)?;
            if let Some((y, x)) = same_unit_pair(&lhs, &rhs).or_else(|| match (&lhs, &rhs) {
                (
                    EvalQty::Compound { value: y, exps: e1 },
                    EvalQty::Compound { value: x, exps: e2 },
                ) if e1 == e2 => Some((*y, *x)),
                _ => None,
            }) {
                return Some(EvalQty::Deg(y.atan2(x).to_degrees()));
            }
            eval_atan2_deferred(lhs, rhs)
        }
        "pow" => {
            let lhs = expr_arg(0)?;
            let rhs = expr_arg(1)?;
            if let (Some(a), Some(b)) = (lhs.to_number(), rhs.to_number()) {
                return Some(EvalQty::Number(css_pow(a, b)));
            }
            if lhs.is_number_like() && rhs.is_number_like() {
                return Some(EvalQty::DeferredNumber(DeferredMathNode::Pow(
                    Box::new(lhs.to_deferred_node()?),
                    Box::new(rhs.to_deferred_node()?),
                )));
            }
            None
        }
        "sqrt" => {
            let arg = expr_arg(0)?;
            if let Some(a) = arg.to_number() {
                Some(EvalQty::Number(a.sqrt()))
            } else if arg.is_number_like() {
                Some(EvalQty::DeferredNumber(DeferredMathNode::Sqrt(Box::new(
                    arg.to_deferred_node()?,
                ))))
            } else {
                None
            }
        }
        "exp" => {
            let arg = expr_arg(0)?;
            if let Some(a) = arg.to_number() {
                Some(EvalQty::Number(a.exp()))
            } else if arg.is_number_like() {
                Some(EvalQty::DeferredNumber(DeferredMathNode::Exp(Box::new(
                    arg.to_deferred_node()?,
                ))))
            } else {
                None
            }
        }
        "log" => {
            let lhs = expr_arg(0)?;
            let rhs = match args.len() {
                1 => None,
                2 => Some(expr_arg(1)?),
                _ => return None,
            };
            if let Some(a) = lhs.to_number()
                && rhs.as_ref().is_none_or(|b| b.to_number().is_some())
            {
                return Some(EvalQty::Number(css_log(a, rhs.and_then(|b| b.to_number()))));
            }
            if lhs.is_number_like() && rhs.as_ref().is_none_or(EvalQty::is_number_like) {
                let b_node = match rhs {
                    Some(b) => Some(Box::new(b.to_deferred_node()?)),
                    None => None,
                };
                return Some(EvalQty::DeferredNumber(DeferredMathNode::Log(
                    Box::new(lhs.to_deferred_node()?),
                    b_node,
                )));
            }
            None
        }
        "hypot" => {
            if args.is_empty() {
                return None;
            }
            let mut vals = Vec::with_capacity(args.len());
            for i in 0..args.len() {
                vals.push(expr_arg(i)?);
            }
            let first = &vals[0];
            if vals.iter().all(|q| same_unit_pair(first, q).is_some()) {
                let mut scalars = Vec::with_capacity(vals.len());
                for q in &vals {
                    let (_, v) = same_unit_pair(first, q)?;
                    scalars.push(v);
                }
                Some(replace_scalar(first, css_hypot(scalars)))
            } else if vals.iter().all(EvalQty::is_number_like) {
                let nodes: Option<Vec<DeferredMathNode>> =
                    vals.iter().map(EvalQty::to_deferred_node).collect();
                Some(EvalQty::DeferredNumber(DeferredMathNode::Hypot(nodes?)))
            } else {
                let (nodes, exps, hint) = combine_deferred_final_args(&vals)?;
                EvalQty::from_deferred_compound(DeferredMathNode::Hypot(nodes), exps, hint)
            }
        }
        "mod" | "rem" => {
            let lhs = expr_arg(0)?;
            let rhs = expr_arg(1)?;
            let is_rem = name == "rem";
            let make_node = |l: DeferredMathNode, r: DeferredMathNode| {
                if is_rem {
                    DeferredMathNode::Rem(Box::new(l), Box::new(r))
                } else {
                    DeferredMathNode::Mod(Box::new(l), Box::new(r))
                }
            };
            if let Some((a, b)) = same_unit_pair(&lhs, &rhs) {
                Some(replace_scalar(&lhs, css_mod_rem(is_rem, a, b)))
            } else if lhs.is_number_like() && rhs.is_number_like() {
                Some(EvalQty::DeferredNumber(make_node(
                    lhs.to_deferred_node()?,
                    rhs.to_deferred_node()?,
                )))
            } else {
                let (nodes, exps, hint) = combine_deferred_final_args(&[lhs, rhs])?;
                let mut iter = nodes.into_iter();
                EvalQty::from_deferred_compound(make_node(iter.next()?, iter.next()?), exps, hint)
            }
        }
        "round" => {
            let (strategy, val_idx, step_idx) = match args.first()? {
                CalcMathArg::Keyword(kw) => {
                    let s = match kw.as_str() {
                        "up" => RoundStrategy::Up,
                        "down" => RoundStrategy::Down,
                        "to-zero" => RoundStrategy::ToZero,
                        "nearest" => RoundStrategy::Nearest,
                        _ => return None,
                    };
                    (s, 1, 2)
                }
                CalcMathArg::Expr(_) => (RoundStrategy::Nearest, 0, 1),
            };
            let lhs = expr_arg(val_idx)?;
            let rhs = if step_idx < args.len() {
                expr_arg(step_idx)?
            } else if lhs.is_number_like() {
                // CSS Values 4: 省略步长仅在被舍入值为无单位 `<number>` 时合法，默认步长为 `1`。
                EvalQty::Number(1.0)
            } else {
                return None;
            };
            if let Some((a, b)) = same_unit_pair(&lhs, &rhs) {
                Some(replace_scalar(&lhs, css_round(strategy, a, b)))
            } else if lhs.is_number_like() && rhs.is_number_like() {
                Some(EvalQty::DeferredNumber(DeferredMathNode::Round(
                    strategy,
                    Box::new(lhs.to_deferred_node()?),
                    Box::new(rhs.to_deferred_node()?),
                )))
            } else {
                let (nodes, exps, hint) = combine_deferred_final_args(&[lhs, rhs])?;
                let mut iter = nodes.into_iter();
                let node = DeferredMathNode::Round(
                    strategy,
                    Box::new(iter.next()?),
                    Box::new(iter.next()?),
                );
                EvalQty::from_deferred_compound(node, exps, hint)
            }
        }
        _ => None,
    }
}

fn qty_scalar(q: &EvalQty) -> Option<f64> {
    match q {
        EvalQty::Number(v)
        | EvalQty::Px(v)
        | EvalQty::Percent(v)
        | EvalQty::Deg(v)
        | EvalQty::Ms(v)
        | EvalQty::Dppx(v)
        | EvalQty::Hz(v) => Some(*v),
        EvalQty::DeferredNumber(_)
        | EvalQty::PxPercent { .. }
        | EvalQty::DeferredMath(_)
        | EvalQty::Compound { .. }
        | EvalQty::LinearCompound { .. }
        | EvalQty::DeferredCompound { .. } => None,
    }
}

fn same_unit_pair(a: &EvalQty, b: &EvalQty) -> Option<(f64, f64)> {
    match (a, b) {
        (EvalQty::Number(x), EvalQty::Number(y))
        | (EvalQty::Px(x), EvalQty::Px(y))
        | (EvalQty::Percent(x), EvalQty::Percent(y))
        | (EvalQty::Deg(x), EvalQty::Deg(y))
        | (EvalQty::Ms(x), EvalQty::Ms(y))
        | (EvalQty::Dppx(x), EvalQty::Dppx(y))
        | (EvalQty::Hz(x), EvalQty::Hz(y)) => Some((*x, *y)),
        _ => None,
    }
}

fn replace_scalar(template: &EvalQty, val: f64) -> EvalQty {
    match template {
        EvalQty::Number(_) | EvalQty::DeferredNumber(_) => EvalQty::Number(val),
        EvalQty::Px(_) => EvalQty::Px(val),
        EvalQty::Percent(_) => EvalQty::Percent(val),
        EvalQty::Deg(_) => EvalQty::Deg(val),
        EvalQty::Ms(_) => EvalQty::Ms(val),
        EvalQty::Dppx(_) => EvalQty::Dppx(val),
        EvalQty::Hz(_) => EvalQty::Hz(val),
        EvalQty::PxPercent { .. }
        | EvalQty::DeferredMath(_)
        | EvalQty::Compound { .. }
        | EvalQty::LinearCompound { .. }
        | EvalQty::DeferredCompound { .. } => EvalQty::Px(val),
    }
}

/// 将 CSS `<percentage>` 按 Values 4 与 Chrome 158 边界夹紧（`NaN -> 0`，有限/无穷钳制至 `±f32::MAX`）。
pub(crate) fn clamp_css_percent(pct: f64, non_negative: bool) -> f64 {
    let max_pct = f64::from(f32::MAX);
    if pct.is_nan() {
        0.0
    } else if non_negative {
        pct.clamp(0.0, max_pct)
    } else {
        pct.clamp(-max_pct, max_pct)
    }
}

/// 将纯百分比转为保真 `LengthPercentage` 与可选计算值串（超出 `FixedPercent` 时始终使用 `PercentExact`）。
pub(crate) fn make_percent_lp_opt_text(
    pct: f64,
    non_negative: bool,
    need_text: bool,
) -> (LengthPercentage, Cow<'static, str>) {
    let v = clamp_css_percent(pct, non_negative);
    let lp = if v.abs() > 214_748.0 {
        MathLengthId::try_intern(DeferredMathNode::PercentExact(MathF64::from_f64(v)))
            .map(LengthPercentage::Math)
            .unwrap_or_else(|| LengthPercentage::Percent(FixedPercent::from_f64_percent(v)))
    } else {
        LengthPercentage::Percent(FixedPercent::from_f64_percent(v))
    };
    let txt = if need_text {
        Cow::Owned(format!("{}%", format_css_number(v)))
    } else {
        Cow::Borrowed("")
    };
    (lp, txt)
}

/// 将混合 `px + pct` 转为保真 `LengthPercentage` 与可选规范 CSS 串（`!need_text` 时跳过字符串格式化分配）：
/// - 任一分量为 `NaN` 时归一为 `0%`（对齐 Chrome 158 `calc(10px + (0/0) * 1%)` -> `0%`）；
/// - `px == 0` 时化简为纯百分比（并在 `non_negative` 下夹紧）；
/// - 超大百分比经 `PercentExact` + `Add`/`Sub` 保持 `3.40282e+38%` 精度而不饱和至 `FixedPercent`。
pub(crate) fn eval_px_percent_lp_opt_text(
    px: f64,
    pct: f64,
    non_negative: bool,
    need_text: bool,
) -> (LengthPercentage, Cow<'static, str>) {
    if px.is_nan() || pct.is_nan() {
        return (
            LengthPercentage::Percent(FixedPercent::ZERO),
            Cow::Borrowed("0%"),
        );
    }
    if px.abs() < 1e-9 {
        return make_percent_lp_opt_text(pct, non_negative, need_text);
    }
    let clamped_pct = clamp_css_percent(pct, false);
    let max_px = f64::from(super::types::MAX_CSS_PX_VALUE);
    let clamped_px = if px.is_infinite() {
        if px.is_sign_positive() {
            max_px
        } else {
            -max_px
        }
    } else {
        px.clamp(-max_px, max_px)
    };
    let needs_non_neg = non_negative && (clamped_px < 0.0 || clamped_pct < 0.0);
    let lp = if clamped_pct.abs() > 214_748.0 {
        let pct_node = DeferredMathNode::PercentExact(MathF64::from_f64(clamped_pct));
        let linear = if clamped_px < 0.0 {
            DeferredMathNode::Sub(
                Box::new(pct_node),
                Box::new(DeferredMathNode::Px(FixedPx::from_f64_px(-clamped_px))),
            )
        } else {
            DeferredMathNode::Add(
                Box::new(pct_node),
                Box::new(DeferredMathNode::Px(FixedPx::from_f64_px(clamped_px))),
            )
        };
        let node = if needs_non_neg {
            DeferredMathNode::ClampNonNegative(Box::new(linear))
        } else {
            linear
        };
        MathLengthId::try_intern(node)
            .map(LengthPercentage::Math)
            .unwrap_or_else(|| LengthPercentage::Calc {
                percent: FixedPercent::from_f64_percent(clamped_pct),
                px: FixedPx::from_f64_px(clamped_px),
            })
    } else if needs_non_neg {
        let linear = DeferredMathNode::Linear {
            percent: FixedPercent::from_f64_percent(clamped_pct),
            px: FixedPx::from_f64_px(clamped_px),
        };
        let clamped = DeferredMathNode::ClampNonNegative(Box::new(linear));
        MathLengthId::try_intern(clamped)
            .map(LengthPercentage::Math)
            .unwrap_or_else(|| LengthPercentage::Calc {
                percent: FixedPercent::from_f64_percent(clamped_pct),
                px: FixedPx::from_f64_px(clamped_px),
            })
    } else {
        LengthPercentage::Calc {
            percent: FixedPercent::from_f64_percent(clamped_pct),
            px: FixedPx::from_f64_px(clamped_px),
        }
    };
    let txt = if need_text {
        Cow::Owned(format_length_percentage(lp))
    } else {
        Cow::Borrowed("")
    };
    (lp, txt)
}

/// 将 `(px, pct)` 线性长度百分比直接格式化为 CSS 计算值字符串，绝不向全局 `MATH_LENGTHS` 驻留。
pub(crate) fn format_px_percent_text(px: f64, pct: f64, non_negative: bool) -> String {
    if px.is_nan() || pct.is_nan() {
        return "0%".to_owned();
    }
    if px.abs() < 1e-9 {
        let c = clamp_css_percent(pct, non_negative);
        return format!("{}%", format_css_number(c));
    }
    let clamped_pct = clamp_css_percent(pct, false);
    let max_px = f64::from(super::types::MAX_CSS_PX_VALUE);
    let clamped_px = if px.is_infinite() {
        if px.is_sign_positive() {
            max_px
        } else {
            -max_px
        }
    } else {
        px.clamp(-max_px, max_px)
    };
    let needs_non_neg = non_negative && (clamped_px < 0.0 || clamped_pct < 0.0);
    if clamped_pct.abs() > 214_748.0 {
        let pct_node = DeferredMathNode::PercentExact(MathF64::from_f64(clamped_pct));
        let linear = if clamped_px < 0.0 {
            DeferredMathNode::Sub(
                Box::new(pct_node),
                Box::new(DeferredMathNode::Px(FixedPx::from_f64_px(-clamped_px))),
            )
        } else {
            DeferredMathNode::Add(
                Box::new(pct_node),
                Box::new(DeferredMathNode::Px(FixedPx::from_f64_px(clamped_px))),
            )
        };
        let node = if needs_non_neg {
            DeferredMathNode::ClampNonNegative(Box::new(linear))
        } else {
            linear
        };
        return node.to_css_string();
    }
    if needs_non_neg {
        let linear = DeferredMathNode::Linear {
            percent: FixedPercent::from_f64_percent(clamped_pct),
            px: FixedPx::from_f64_px(clamped_px),
        };
        return DeferredMathNode::ClampNonNegative(Box::new(linear)).to_css_string();
    }
    format_length_percentage(LengthPercentage::Calc {
        percent: FixedPercent::from_f64_percent(clamped_pct),
        px: FixedPx::from_f64_px(clamped_px),
    })
}

/// 将计算像素值按浏览器规范格式化（例如 `16px`、`0.4px`、`3.35544e+07px`）。
pub(crate) fn format_css_px(px: f64) -> String {
    let clamped = if px.is_nan() {
        0.0
    } else if px.is_infinite() {
        if px.is_sign_positive() {
            f64::from(super::types::MAX_CSS_PX_VALUE)
        } else {
            -f64::from(super::types::MAX_CSS_PX_VALUE)
        }
    } else {
        px.clamp(
            -f64::from(super::types::MAX_CSS_PX_VALUE),
            f64::from(super::types::MAX_CSS_PX_VALUE),
        )
    };
    format!("{}px", format_css_number(clamped))
}

/// 格式化延迟 `calc(...)` 树内部数值：保留 CSS Values 4 关键字 `NaN`/`infinity`/`-infinity`
/// 以支撑 `@property` 序列化与 `var()` 往返求值，有限值复用 [`format_css_number`]。
pub(crate) fn format_calc_number(v: f64) -> String {
    if v.is_nan() {
        "NaN".to_owned()
    } else if v.is_infinite() {
        if v.is_sign_positive() {
            "infinity".to_owned()
        } else {
            "-infinity".to_owned()
        }
    } else {
        format_css_number(v)
    }
}

/// 将浮点数按 CSSOM / Blink `%.6g`（6 位有效数字，无尾随零，指数 `< -4` 或 `>= 6` 用科学计数法）规范格式化；
/// `-0` / `NaN` 归零，`±infinity` 钳制至 `±f64::MAX`，永不泄漏裸 `NaN`/`inf`。
pub(crate) fn format_css_number(v: f64) -> String {
    if v.is_nan() || v == 0.0 {
        return "0".to_owned();
    }
    let finite = if v.is_infinite() {
        if v.is_sign_positive() {
            f64::MAX
        } else {
            -f64::MAX
        }
    } else {
        v
    };
    let sign = if finite.is_sign_negative() { "-" } else { "" };
    let abs = finite.abs();
    // 借助 `{abs:.5e}` 完成 6 位有效数字的 IEEE 四舍五入（含 `9.999999` 进位）。
    let sci = format!("{abs:.5e}");
    let Some((mant_str, exp_str)) = sci.split_once('e') else {
        return "0".to_owned();
    };
    let exp: i32 = exp_str.parse().unwrap_or(0);
    if !(-4..6).contains(&exp) {
        let trimmed = mant_str.trim_end_matches('0').trim_end_matches('.');
        let exp_sign = if exp >= 0 { '+' } else { '-' };
        return format!("{sign}{trimmed}e{exp_sign}{:02}", exp.abs());
    }
    let digits: String = mant_str.chars().filter(|&c| c != '.').collect();
    let trimmed = digits.trim_end_matches('0');
    if exp < 0 {
        let zeros = (-exp - 1) as usize;
        format!("{sign}0.{}{trimmed}", "0".repeat(zeros))
    } else {
        let int_len = (exp + 1) as usize;
        if trimmed.len() <= int_len {
            format!("{sign}{trimmed}{}", "0".repeat(int_len - trimmed.len()))
        } else {
            format!("{sign}{}.{}", &trimmed[..int_len], &trimmed[int_len..])
        }
    }
}

/// 格式化 `LengthPercentage` 为 CSS 计算值字符串。
pub(crate) fn format_length_percentage(lp: LengthPercentage) -> String {
    match lp {
        LengthPercentage::Px(px) => format_css_px(px.to_f64_px()),
        LengthPercentage::Percent(pct) => format!("{}%", format_css_number(pct.to_f64_percent())),
        LengthPercentage::Calc { percent, px } => {
            let p = format!("{}%", format_css_number(percent.to_f64_percent()));
            let l = px.to_f64_px();
            if l < 0.0 {
                format!("calc({p} - {})", format_css_px(-l))
            } else {
                format!("calc({p} + {})", format_css_px(l))
            }
        }
        LengthPercentage::Math(id) => id.to_css_string(),
    }
}

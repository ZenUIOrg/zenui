//! W3C CSS Borders 4 `corner-shape` / `superellipse(K)` 值类型、单源文法校验与平滑插值。
//!
//! 严格满足 `zenui-style` 定点确定性 `Copy + Eq + Hash` 契约（零裸浮点字段）：
//! - [`CornerShapeVal`] 为 4 字节紧凑表示，以 `K * 10_000` 编码有限超椭圆曲率指数，并以 `i32::MAX` / `i32::MIN`
//!   精确表达 `square`（`+infinity`）与 `notch`（`-infinity`）；
//! - 校验器 `is_valid_corner_shape_item` 由 `CURRENT` 能力矩阵、`FULL_CASCADE` 预级联过滤、`@supports`
//!   与简写展开共享同一事实源，杜绝多入口漂移；
//! - 动效插值沿 W3C CSS Borders 4 规范化对角半角进度 `h(K) ∈ [0, 1]` 线性推进，使 `notch <-> scoop <-> bevel <-> round <-> squircle <-> square`
//!   全区间连续平滑且无无穷大发散。

use std::fmt;

use zenui_css_value_parse::value::CssValue;

use super::calc_eval::{CalcContext, EvalQty, eval_css_qty};
use super::capability::CapabilityError;
use super::capability_calc::{CalcExpected, as_ident_lower, check_calc_type, space_items};
use super::capability_values::unsupported;

/// `CornerShapeVal` 有限指数 `K` 的定点缩放因子（`1e-4` 精度）。
const CORNER_SHAPE_SCALE: f64 = 10_000.0;
/// 超过该绝对阈值的有限指数 `K` 在几何上与 `±infinity`（`square`/`notch`）无差别。
const CORNER_SHAPE_MAX_FINITE_K: f64 = 100_000.0;

/// W3C CSS Borders 4 单角 `corner-shape` 计算值（4 B `Copy + Eq + Hash`）。
///
/// 数学约定（按 W3C CSS Borders 4 `superellipse(K)`）：
/// - 凸角（`K >= 0`，指数 `p = 2^K`）：`(1 - s)^p + (1 - t)^p = 1`，其中 `bevel`（`K = 0, p = 1`）、
///   `round`（`K = 1, p = 2`）、`squircle`（`K = 2, p = 4`）、`square`（`K = +∞`）；
/// - 凹角（`K < 0`，指数 `p = 2^|K|`）：对角对称补集 `s^p + t^p = 1`，其中 `scoop`（`K = -1, p = 2`）、
///   `notch`（`K = -∞`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CornerShapeVal(i32);

impl CornerShapeVal {
    /// `notch` = `superellipse(-infinity)`（90° 内切缺口）。
    pub const NOTCH: Self = Self(i32::MIN);
    /// `scoop` = `superellipse(-1)`（凹四分之一椭圆）。
    pub const SCOOP: Self = Self(-10_000);
    /// `bevel` = `superellipse(0)`（直线倒角）。
    pub const BEVEL: Self = Self(0);
    /// `round` = `superellipse(1)`（标准凸四分之一椭圆，CSS 初始值）。
    pub const ROUND: Self = Self(10_000);
    /// `squircle` = `superellipse(2)`（`p = 4` 超椭圆）。
    pub const SQUIRCLE: Self = Self(20_000);
    /// `square` = `superellipse(infinity)`（直角，不切角）。
    pub const SQUARE: Self = Self(i32::MAX);

    /// 从浮点超椭圆参数 `K ∈ [-∞, +∞]` 构造紧凑定点值（`NaN` 按 CSS Values 4 退化为 `bevel` `0`）。
    #[must_use]
    pub fn from_f64(k: f64) -> Self {
        if k.is_nan() {
            return Self::BEVEL;
        }
        if k >= CORNER_SHAPE_MAX_FINITE_K {
            return Self::SQUARE;
        }
        if k <= -CORNER_SHAPE_MAX_FINITE_K {
            return Self::NOTCH;
        }
        let scaled = (k * CORNER_SHAPE_SCALE).round() as i32;
        if scaled == i32::MAX {
            Self::SQUARE
        } else if scaled == i32::MIN {
            Self::NOTCH
        } else {
            Self(scaled)
        }
    }

    /// 返回对应的超椭圆指数 `K`（`Square` 为 `+∞`，`Notch` 为 `-∞`）。
    #[must_use]
    pub fn k_f64(self) -> f64 {
        match self.0 {
            i32::MAX => f64::INFINITY,
            i32::MIN => f64::NEG_INFINITY,
            raw => f64::from(raw) / CORNER_SHAPE_SCALE,
        }
    }

    /// 返回超椭圆幂次 `p = 2^|K|`（`Square` 与 `Notch` 返回 `+∞`）。
    #[must_use]
    pub fn exponent_p(self) -> f64 {
        let k = self.k_f64();
        if k.is_infinite() {
            f64::INFINITY
        } else {
            2.0_f64.powf(k.abs())
        }
    }

    /// 是否为凸角或退化直线（`K >= 0`，含 `bevel`/`round`/`squircle`/`square`）。
    #[must_use]
    pub const fn is_convex(self) -> bool {
        self.0 >= 0
    }

    /// 是否为凹角（`K < 0`，含 `scoop`/`notch`）。
    #[must_use]
    pub const fn is_concave(self) -> bool {
        self.0 < 0
    }

    /// 是否为标准 `round`（`K == 1`）。
    #[must_use]
    pub const fn is_round(self) -> bool {
        self.0 == Self::ROUND.0
    }

    /// 是否为直角 `square`（`K == +∞`）。
    #[must_use]
    pub const fn is_square(self) -> bool {
        self.0 == Self::SQUARE.0
    }

    /// 是否为内切缺口 `notch`（`K == -∞`）。
    #[must_use]
    pub const fn is_notch(self) -> bool {
        self.0 == Self::NOTCH.0
    }

    /// 计算 W3C CSS Borders 4 规范化对角半角进度 `h(K) ∈ [0, 1]`：
    /// `square -> 0`, `squircle -> 1 - 2^(-1/4)`, `round -> 1 - 2^(-1/2)`,
    /// `bevel -> 0.5`, `scoop -> 2^(-1/2)`, `notch -> 1`。
    #[must_use]
    pub fn half_corner_progress(self) -> f64 {
        if self.is_square() {
            return 0.0;
        }
        if self.is_notch() {
            return 1.0;
        }
        let k = self.k_f64();
        if k == 0.0 {
            0.5
        } else if k > 0.0 {
            1.0 - 2.0_f64.powf(-2.0_f64.powf(-k))
        } else {
            2.0_f64.powf(-2.0_f64.powf(k))
        }
    }

    /// 从规范化对角半角进度 `h ∈ [0, 1]` 反解 [`CornerShapeVal`]。
    #[must_use]
    pub fn from_half_corner_progress(h: f64) -> Self {
        if !h.is_finite() {
            return Self::BEVEL;
        }
        if h <= 1e-12 {
            return Self::SQUARE;
        }
        if h >= 1.0 - 1e-12 {
            return Self::NOTCH;
        }
        if (h - 0.5).abs() <= 1e-12 {
            return Self::BEVEL;
        }
        let k = if h < 0.5 {
            -(-(1.0 - h).log2()).log2()
        } else {
            (-h.log2()).log2()
        };
        Self::from_f64(k)
    }

    /// 沿对角半角进度对两个角形状执行连续平滑插值（`t ∈ [0, 1]`）。
    #[must_use]
    pub fn interpolate(self, to: Self, t: f64) -> Self {
        if self == to {
            return self;
        }
        let ha = self.half_corner_progress();
        let hb = to.half_corner_progress();
        Self::from_half_corner_progress((ha + (hb - ha) * t).clamp(0.0, 1.0))
    }

    /// 序列化为规范 CSS 文本（精确命中标准关键字时输出关键字，其余输出 `superellipse(<number>)`）。
    #[must_use]
    pub fn to_css_string(self) -> String {
        match self {
            Self::ROUND => "round".to_owned(),
            Self::SCOOP => "scoop".to_owned(),
            Self::BEVEL => "bevel".to_owned(),
            Self::NOTCH => "notch".to_owned(),
            Self::SQUARE => "square".to_owned(),
            Self::SQUIRCLE => "squircle".to_owned(),
            Self(raw) => {
                let neg = raw < 0;
                let mag = raw.unsigned_abs();
                let int_part = mag / 10_000;
                let frac_part = mag % 10_000;
                let sign = if neg { "-" } else { "" };
                if frac_part == 0 {
                    format!("superellipse({sign}{int_part})")
                } else {
                    let frac_str = format!("{frac_part:04}");
                    let trimmed = frac_str.trim_end_matches('0');
                    format!("superellipse({sign}{int_part}.{trimmed})")
                }
            }
        }
    }
}

impl Default for CornerShapeVal {
    fn default() -> Self {
        Self::ROUND
    }
}

impl fmt::Debug for CornerShapeVal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_css_string())
    }
}

/// 盒模型四角的 `corner-shape` 计算值（16 B `Copy + Eq + Hash`，默认四角均为 `round`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CornerShapes {
    /// 左上角形状（`corner-top-left-shape`）。
    pub top_left: CornerShapeVal,
    /// 右上角形状（`corner-top-right-shape`）。
    pub top_right: CornerShapeVal,
    /// 右下角形状（`corner-bottom-right-shape`）。
    pub bottom_right: CornerShapeVal,
    /// 左下角形状（`corner-bottom-left-shape`）。
    pub bottom_left: CornerShapeVal,
}

impl CornerShapes {
    /// 四角均为标准 `round`（CSS 初始值）。
    pub const ROUND: Self = Self::all(CornerShapeVal::ROUND);

    /// 四角统一设为同一形状。
    #[must_use]
    pub const fn all(shape: CornerShapeVal) -> Self {
        Self {
            top_left: shape,
            top_right: shape,
            bottom_right: shape,
            bottom_left: shape,
        }
    }

    /// 四角是否均为默认 `round`。
    #[must_use]
    pub const fn is_all_round(self) -> bool {
        self.top_left.is_round()
            && self.top_right.is_round()
            && self.bottom_right.is_round()
            && self.bottom_left.is_round()
    }

    /// 是否包含任一凹角（`K < 0`）。
    #[must_use]
    pub const fn has_concave(self) -> bool {
        self.top_left.is_concave()
            || self.top_right.is_concave()
            || self.bottom_right.is_concave()
            || self.bottom_left.is_concave()
    }

    /// 按顺时针顺序 `[TL, TR, BR, BL]` 返回数组。
    #[must_use]
    pub const fn to_array(self) -> [CornerShapeVal; 4] {
        [
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ]
    }
}

impl Default for CornerShapes {
    fn default() -> Self {
        Self::ROUND
    }
}

/// 校验单个 `<corner-shape-value>` AST 节点是否合法（`CURRENT`、`FULL_CASCADE`、`@supports` 与简写展开共用单源）。
pub(crate) fn is_valid_corner_shape_item(v: &CssValue, allow_var: bool) -> bool {
    if allow_var && matches!(v, CssValue::Var { .. }) {
        return true;
    }
    if let Some(kw) = as_ident_lower(v) {
        return matches!(
            kw.as_str(),
            "round" | "scoop" | "bevel" | "notch" | "square" | "squircle"
        );
    }
    if let CssValue::Function { name, args } = v
        && name.eq_ignore_ascii_case("superellipse")
        && let [arg] = args.as_slice()
    {
        return match arg {
            CssValue::Var { .. } => allow_var,
            CssValue::Number(n) => n.is_finite(),
            CssValue::Ident(s) => {
                s.eq_ignore_ascii_case("infinity") || s.eq_ignore_ascii_case("-infinity")
            }
            CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::Number, allow_var),
            _ => false,
        };
    }
    false
}

/// 在 `CURRENT` 能力矩阵下校验 `corner-shape`（`max_items = 4`）或其单角长手（`max_items = 1`）。
pub(super) fn check_s01_corner_shape(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid `corner-shape` value",
            "use `round`, `scoop`, `bevel`, `notch`, `square`, `squircle`, or `superellipse(<number> | infinity | -infinity)`",
        ));
    };
    if !items.is_empty()
        && items.len() <= max_items
        && items.iter().all(|it| is_valid_corner_shape_item(it, true))
    {
        Ok(())
    } else {
        Err(unsupported!(
            prop_name,
            raw_value,
            if max_items == 1 {
                "corner shape longhand expects a single valid `<corner-shape-value>`"
            } else {
                "`corner-shape` expects 1 to 4 valid `<corner-shape-value>` tokens"
            },
            "use `round`, `scoop`, `bevel`, `notch`, `square`, `squircle`, or `superellipse(<number> | infinity | -infinity)`",
        ))
    }
}

/// 将单角 `<corner-shape-value>` 求值为 [`CornerShapeVal`]。
pub(crate) fn eval_corner_shape_value(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<CornerShapeVal> {
    if let Some(kw) = as_ident_lower(value) {
        return match kw.as_str() {
            "round" => Some(CornerShapeVal::ROUND),
            "scoop" => Some(CornerShapeVal::SCOOP),
            "bevel" => Some(CornerShapeVal::BEVEL),
            "notch" => Some(CornerShapeVal::NOTCH),
            "square" => Some(CornerShapeVal::SQUARE),
            "squircle" => Some(CornerShapeVal::SQUIRCLE),
            _ => None,
        };
    }
    if let CssValue::Function { name, args } = value
        && name.eq_ignore_ascii_case("superellipse")
        && let [arg] = args.as_slice()
    {
        return match arg {
            CssValue::Number(n) if n.is_finite() => Some(CornerShapeVal::from_f64(*n)),
            CssValue::Ident(s) if s.eq_ignore_ascii_case("infinity") => {
                Some(CornerShapeVal::SQUARE)
            }
            CssValue::Ident(s) if s.eq_ignore_ascii_case("-infinity") => {
                Some(CornerShapeVal::NOTCH)
            }
            CssValue::Calc(_) => match eval_css_qty(arg, calc_ctx)? {
                EvalQty::Number(n) => Some(CornerShapeVal::from_f64(n)),
                _ => None,
            },
            _ => None,
        };
    }
    None
}

/// 比较两份计算样式在指定物理 `corner-*-shape` 属性上是否不同。
pub(crate) fn corner_shape_differs(
    a: &super::computed::ComputedStyle,
    b: &super::computed::ComputedStyle,
    prop: super::property::StandardProperty,
) -> bool {
    let sa = a.paint.corner_shapes_or_default();
    let sb = b.paint.corner_shapes_or_default();
    match prop {
        super::property::StandardProperty::CornerTopLeftShape => sa.top_left != sb.top_left,
        super::property::StandardProperty::CornerTopRightShape => sa.top_right != sb.top_right,
        super::property::StandardProperty::CornerBottomRightShape => {
            sa.bottom_right != sb.bottom_right
        }
        super::property::StandardProperty::CornerBottomLeftShape => {
            sa.bottom_left != sb.bottom_left
        }
        _ => false,
    }
}

/// 拷贝指定物理 `corner-*-shape` 属性至目标计算样式。
pub(crate) fn copy_corner_shape_prop(
    src: &super::computed::ComputedStyle,
    dst: &mut super::computed::ComputedStyle,
    prop: super::property::StandardProperty,
) {
    let s = src.paint.corner_shapes_or_default();
    let mut d = dst.paint.corner_shapes_or_default();
    match prop {
        super::property::StandardProperty::CornerTopLeftShape => d.top_left = s.top_left,
        super::property::StandardProperty::CornerTopRightShape => d.top_right = s.top_right,
        super::property::StandardProperty::CornerBottomRightShape => {
            d.bottom_right = s.bottom_right
        }
        super::property::StandardProperty::CornerBottomLeftShape => d.bottom_left = s.bottom_left,
        _ => return,
    }
    dst.paint.corner_shapes = (!d.is_all_round()).then(|| Box::new(d));
}

/// 连续插值指定物理 `corner-*-shape` 属性并写入目标计算样式。
pub(crate) fn interpolate_corner_shape_prop(
    from: &super::computed::ComputedStyle,
    to: &super::computed::ComputedStyle,
    t: f64,
    dst: &mut super::computed::ComputedStyle,
    prop: super::property::StandardProperty,
) -> bool {
    let a = from.paint.corner_shapes_or_default();
    let b = to.paint.corner_shapes_or_default();
    let mut d = dst.paint.corner_shapes_or_default();
    match prop {
        super::property::StandardProperty::CornerTopLeftShape => {
            d.top_left = a.top_left.interpolate(b.top_left, t)
        }
        super::property::StandardProperty::CornerTopRightShape => {
            d.top_right = a.top_right.interpolate(b.top_right, t)
        }
        super::property::StandardProperty::CornerBottomRightShape => {
            d.bottom_right = a.bottom_right.interpolate(b.bottom_right, t)
        }
        super::property::StandardProperty::CornerBottomLeftShape => {
            d.bottom_left = a.bottom_left.interpolate(b.bottom_left, t)
        }
        _ => return false,
    }
    dst.paint.corner_shapes = (!d.is_all_round()).then(|| Box::new(d));
    true
}

#[cfg(all(test, feature = "runtime-css"))]
mod tests {
    use super::*;
    use crate::cascade::animate::{AnimatableProp, interpolate_property_into};
    use crate::cascade::capability::CapabilityMatrix;
    use crate::cascade::property::{CustomPropId, StandardProperty};
    use crate::cascade::{
        CompiledSheet, Environment, Facts, Inherited, InlineDecl, NodeFacts, Resolve, StyleLayers,
    };

    fn resolve_current_css(css: &str) -> super::super::ResolveTrace {
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("expected CURRENT to accept `{css}`, got {e}"));
        let env = Environment::new();
        let facts = Facts::standalone(NodeFacts::new("view").with_class("x"));
        Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect("resolve")
    }

    #[test]
    fn corner_shape_keywords_superellipse_shorthand_logical_and_interpolation() {
        // 1. Shorthand 1..4 expansion, logical RTL flip, and canonical CSSOM formatting
        let tr_ltr = resolve_current_css(
            ".x { corner-shape: bevel squircle scoop; corner-start-start-shape: notch; }",
        );
        let cs_ltr = tr_ltr.style.paint.corner_shapes_or_default();
        assert_eq!(cs_ltr.top_left, CornerShapeVal::NOTCH);
        assert_eq!(cs_ltr.top_right, CornerShapeVal::SQUIRCLE);
        assert_eq!(cs_ltr.bottom_right, CornerShapeVal::SCOOP);
        assert_eq!(cs_ltr.bottom_left, CornerShapeVal::SQUIRCLE);
        assert_eq!(tr_ltr.computed_value("corner-top-left-shape"), "notch");
        assert_eq!(tr_ltr.computed_value("corner-top-right-shape"), "squircle");
        assert_eq!(tr_ltr.computed_value("corner-bottom-right-shape"), "scoop");

        let tr_rtl = resolve_current_css(
            ".x { direction: rtl; corner-shape: round; corner-start-start-shape: superellipse(1.5); corner-end-end-shape: superellipse(-infinity); }",
        );
        let cs_rtl = tr_rtl.style.paint.corner_shapes_or_default();
        assert_eq!(cs_rtl.top_right, CornerShapeVal::from_f64(1.5));
        assert_eq!(cs_rtl.bottom_left, CornerShapeVal::NOTCH);
        assert_eq!(
            tr_rtl.computed_value("corner-top-right-shape"),
            "superellipse(1.5)"
        );
        assert_eq!(tr_rtl.computed_value("corner-bottom-left-shape"), "notch");

        // 2. Superellipse(calc(...)) and infinity / -infinity canonical mapping
        let tr_calc = resolve_current_css(
            ".x { corner-top-left-shape: superellipse(calc(1 + 1)); corner-top-right-shape: superellipse(infinity); corner-bottom-right-shape: superellipse(0); corner-bottom-left-shape: superellipse(-1); }",
        );
        let cs_calc = tr_calc.style.paint.corner_shapes_or_default();
        assert_eq!(cs_calc.top_left, CornerShapeVal::SQUIRCLE);
        assert_eq!(cs_calc.top_right, CornerShapeVal::SQUARE);
        assert_eq!(cs_calc.bottom_right, CornerShapeVal::BEVEL);
        assert_eq!(cs_calc.bottom_left, CornerShapeVal::SCOOP);

        // 3. Smooth half-corner-progress interpolation across notch <-> bevel <-> square
        let from = resolve_current_css(".x { corner-shape: notch; }").style;
        let to = resolve_current_css(".x { corner-shape: square; }").style;
        let mut mid = from.clone();
        assert!(interpolate_property_into(
            &from,
            &to,
            AnimatableProp::Standard(StandardProperty::CornerTopLeftShape),
            0.5,
            false,
            &mut mid,
        ));
        assert_eq!(
            mid.paint.corner_shapes_or_default().top_left,
            CornerShapeVal::BEVEL
        );

        // 4. Default `round` allocates no Box on PaintStyle
        let def = resolve_current_css(".x { corner-shape: round; }").style;
        assert!(def.paint.corner_shapes().is_none());
    }

    #[test]
    fn corner_shape_capability_gates_and_parallel_safe_zero_pool_pollution() {
        let cur = CapabilityMatrix::CURRENT;
        let full = CapabilityMatrix::FULL_CASCADE;

        // Valid forms accepted by CURRENT, FULL_CASCADE, and @supports
        for valid in [
            "corner-shape: squircle",
            "corner-shape: bevel scoop notch square",
            "corner-top-left-shape: superellipse(2.5)",
            "corner-bottom-right-shape: superellipse(-infinity)",
            "corner-shape: superellipse(calc(3 / 2))",
        ] {
            assert!(
                cur.check_inline_style_css(valid).is_ok(),
                "CURRENT: {valid}"
            );
            assert!(full.check_inline_style_css(valid).is_ok(), "FULL: {valid}");
            assert_eq!(
                cur.evaluate_supports_css(&format!("({valid})")),
                Ok(true),
                "@supports CURRENT: {valid}"
            );
            assert_eq!(
                full.evaluate_supports_css(&format!("({valid})")),
                Ok(true),
                "@supports FULL: {valid}"
            );
        }

        // Invalid forms rejected consistently across CURRENT, FULL_CASCADE, @supports, and zero pool write
        let sentinel = "--cs-err-sentinel-stage4a2-unique";
        for bad in [
            "corner-shape: foo",
            "corner-shape: round round round round round",
            "corner-top-left-shape: bevel squircle",
            "corner-top-left-shape: superellipse()",
            "corner-top-left-shape: superellipse(2px)",
            "corner-top-left-shape: superellipse(NaN)",
            "corner-top-left-shape: superellipse(1 2)",
            "corner-top-left-shape: superellipse(calc(10px))",
        ] {
            assert!(
                cur.check_inline_style_css(bad).is_err(),
                "CURRENT must reject `{bad}`"
            );
            assert!(
                full.check_inline_style_css(bad).is_err(),
                "FULL must reject `{bad}`"
            );
            assert_eq!(
                cur.evaluate_supports_css(&format!("({bad})")),
                Ok(false),
                "@supports CURRENT must reject `{bad}`"
            );
            assert_eq!(
                full.evaluate_supports_css(&format!("({bad})")),
                Ok(false),
                "@supports FULL must reject `{bad}`"
            );
        }

        // Two-phase atomicity probe (parallel-safe unique sentinel, never global count!)
        let bad_sheet =
            format!(".x {{ {sentinel}: 1; corner-top-left-shape: superellipse(2px); }}");
        assert!(CompiledSheet::parse_css(&bad_sheet, cur).is_err());
        assert!(
            CustomPropId::lookup_existing(sentinel).is_none(),
            "failed sheet parse must not pollute PROP_INTERNER"
        );
        let ok_inline =
            InlineDecl::parse_css(&format!("{sentinel}: 1; corner-shape: squircle;"), cur)
                .expect("positive control must succeed");
        assert_eq!(ok_inline.len(), 2);
        assert!(
            CustomPropId::lookup_existing(sentinel).is_some(),
            "positive control probe must confirm interning"
        );
    }
}

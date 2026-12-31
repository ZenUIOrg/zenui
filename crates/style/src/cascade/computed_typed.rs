//! S01 渲染器直接消费的类型化计算样式值（定点、`Eq`，帧路径零 CSS 字符串解析）。
//!
//! 涵盖 `object-position`、CSS Grid 轨道与线定位、2D `transform` 操作列表、
//! `transition` 属性掩码与三次贝塞尔缓动曲线，以及内置循环动画标识。
//! 所有类型在 `resolve_apply` 阶段直接由已解析的 `CssValue` AST 求值产出，
//! `zenui-render` 读取后直接映射到 Taffy / Vello，无需再解析任何 CSS 文本。

use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator, Unit};

use super::calc_eval::{CalcContext, EvalQty, eval_angle_deg_f64, eval_css_qty, eval_length_px};
use super::resolve_apply_eval::eval_integer;
use super::types::{
    DeferredMathNode, FixedDeg, FixedFactor, FixedPercent, FixedPx, LengthPercentage, MathLengthId,
};

/// `object-position` 的类型化二维定位（默认 `50% 50%`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjectPositionVal {
    /// 水平偏移（相对剩余空间）。
    pub x: LengthPercentage,
    /// 垂直偏移（相对剩余空间）。
    pub y: LengthPercentage,
}

impl ObjectPositionVal {
    /// CSS 初始值 `50% 50%`（居中）。
    pub const CENTER: Self = Self {
        x: LengthPercentage::Percent(FixedPercent::from_raw(500_000)),
        y: LengthPercentage::Percent(FixedPercent::from_raw(500_000)),
    };
}

impl Default for ObjectPositionVal {
    fn default() -> Self {
        Self::CENTER
    }
}

/// CSS Grid 轨道宽度原子（`<track-breadth>`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GridTrackBreadth {
    /// 固定像素长度。
    Px(FixedPx),
    /// 相对网格容器尺寸的百分比。
    Percent(FixedPercent),
    /// 线性混合 `calc(p% + l px)`。
    Calc {
        /// 百分比分量。
        percent: FixedPercent,
        /// 绝对像素分量。
        px: FixedPx,
    },
    /// 延迟混合数学长度（`calc()`/`min()`/`max()`/`clamp()`）。
    Math(MathLengthId),
    /// 弹性分数轨道（`fr`）。
    Fr(FixedFactor),
    /// `auto`
    Auto,
    /// `min-content`
    MinContent,
    /// `max-content`
    MaxContent,
}

/// 单条 CSS Grid 轨道尺寸定义（`<track-size>`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GridTrackSize {
    /// 单一宽度。
    Breadth(GridTrackBreadth),
    /// `minmax(min, max)`。
    MinMax(GridTrackBreadth, GridTrackBreadth),
    /// `fit-content(<length-percentage>)`。
    FitContent(LengthPercentage),
}

/// `repeat(...)` 的重复次数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GridRepeatCount {
    /// 固定正整数次数。
    Count(u16),
    /// `auto-fill`
    AutoFill,
    /// `auto-fit`
    AutoFit,
}

/// 单条网格线位置上的一组具名线标识。
pub type GridLineNames = Arc<[Arc<str>]>;

/// 按轨道线位置对齐的具名线集合（为空或严格等于相邻轨道项数加一）。
pub type GridLineNameList = Arc<[GridLineNames]>;

/// CSS Grid 模板轨道列表项（单轨或 `repeat(...)`）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum GridTrackEntry {
    /// 单条轨道。
    Single(GridTrackSize),
    /// 重复轨道组。
    Repeat {
        /// 重复次数或自动填充模式。
        count: GridRepeatCount,
        /// 每次重复的轨道模板。
        tracks: Arc<[GridTrackSize]>,
        /// 每次重复内按轨道线位置对齐的具名线集合（为空或严格等于 `tracks.len() + 1`）。
        line_names: GridLineNameList,
    },
}

/// `grid-template-areas` 中单个具名矩形区域的 1-based 网格线范围。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GridTemplateAreaRect {
    /// 区域名称。
    pub name: Arc<str>,
    /// 起始行线（1-based，含）。
    pub row_start: u16,
    /// 结束行线（1-based，不含，严格大于 `row_start`）。
    pub row_end: u16,
    /// 起始列线（1-based，含）。
    pub column_start: u16,
    /// 结束列线（1-based，不含，严格大于 `column_start`）。
    pub column_end: u16,
}

/// `grid-template-areas` 的类型化矩形模板（含 `.` 匿名单元决定的行列总数）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GridTemplateAreasVal {
    /// 规范排序后的具名区域列表。
    pub areas: Arc<[GridTemplateAreaRect]>,
    /// 模板总行数。
    pub row_count: u16,
    /// 模板总列数。
    pub column_count: u16,
}

/// `grid-column-start/end` 与 `grid-row-start/end` 的类型化线定位。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum GridLinePlacement {
    /// `auto`
    #[default]
    Auto,
    /// 非零网格线编号（支持负索引从末尾计数）。
    Line(i16),
    /// 具名网格线或区域定位（`index == 0` 表示未显式写编号，优先解析 `<name>-start`/`<name>-end`）。
    NamedLine(Arc<str>, i16),
    /// `span <n>`（正整数跨轨数）。
    Span(u16),
    /// `span <n>? <custom-ident>`（`count == 0` 表示省略计数，等价于跨至第 1 条同名线）。
    NamedSpan(Arc<str>, u16),
}

/// 单步 2D `transform` 操作（保持作者声明顺序，支持含百分比的平移、错切与 2D 仿射矩阵）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transform2dOp {
    /// `translate(x, y)` / `translateX(x)` / `translateY(y)`
    Translate(LengthPercentage, LengthPercentage),
    /// `scale(x, y)` / `scaleX(x)` / `scaleY(y)`
    Scale(FixedFactor, FixedFactor),
    /// `rotate(deg)` / `rotateZ(deg)`
    Rotate(FixedDeg),
    /// `skew(ax, ay)` / `skewX(ax)` / `skewY(ay)`
    Skew(FixedDeg, FixedDeg),
    /// `matrix(a, b, c, d, e, f)`（前 4 项为线性系数，后 2 项为像素平移）
    Matrix {
        /// 水平缩放/旋转分量 `a`。
        a: FixedFactor,
        /// 垂直错切/旋转分量 `b`。
        b: FixedFactor,
        /// 水平错切/旋转分量 `c`。
        c: FixedFactor,
        /// 垂直缩放/旋转分量 `d`。
        d: FixedFactor,
        /// 水平平移 `e`（像素）。
        e: FixedPx,
        /// 垂直平移 `f`（像素）。
        f: FixedPx,
    },
}

/// `transform-box` 计算值（CSS Transforms 1）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TransformBoxVal {
    /// `content-box`
    ContentBox,
    /// `border-box`
    BorderBox,
    /// `fill-box`
    FillBox,
    /// `stroke-box`
    StrokeBox,
    /// `view-box`（CSS 初始值）
    #[default]
    ViewBox,
}

impl TransformBoxVal {
    /// 返回标准 CSS 关键字文本。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::ContentBox => "content-box",
            Self::BorderBox => "border-box",
            Self::FillBox => "fill-box",
            Self::StrokeBox => "stroke-box",
            Self::ViewBox => "view-box",
        }
    }

    /// 从 CSS 关键字解析（ASCII 大小写无关）。
    #[must_use]
    pub fn from_css(kw: &str) -> Option<Self> {
        match kw.to_ascii_lowercase().as_str() {
            "content-box" => Some(Self::ContentBox),
            "border-box" => Some(Self::BorderBox),
            "fill-box" => Some(Self::FillBox),
            "stroke-box" => Some(Self::StrokeBox),
            "view-box" => Some(Self::ViewBox),
            _ => None,
        }
    }
}

/// `content` 属性的渲染器消费类型化值（帧路径零 CSS 字符串转义解码）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContentVal {
    /// `normal`（普通元素初始值；在 `::before`/`::after` 上规范化为 `None`）。
    #[default]
    Normal,
    /// `none`（不生成伪元素盒）。
    None,
    /// 纯文本生成内容（已解引号与转义，空串 `""` 表示生成空装饰盒）。
    Text(Arc<str>),
}

/// `transition-timing-function` 的三次贝塞尔控制点（定点因子）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TransitionEasing {
    /// 第一个控制点 X（`0.0..=1.0`）。
    pub x1: FixedFactor,
    /// 第一个控制点 Y。
    pub y1: FixedFactor,
    /// 第二个控制点 X（`0.0..=1.0`）。
    pub x2: FixedFactor,
    /// 第二个控制点 Y。
    pub y2: FixedFactor,
}

impl TransitionEasing {
    /// `linear` (`cubic-bezier(0, 0, 1, 1)`)
    pub const LINEAR: Self = Self::from_raw(0, 0, 1_000_000, 1_000_000);
    /// `ease` (`cubic-bezier(0.25, 0.1, 0.25, 1)`)
    pub const EASE: Self = Self::from_raw(250_000, 100_000, 250_000, 1_000_000);
    /// `ease-in` (`cubic-bezier(0.42, 0, 1, 1)`)
    pub const EASE_IN: Self = Self::from_raw(420_000, 0, 1_000_000, 1_000_000);
    /// `ease-out` (`cubic-bezier(0, 0, 0.58, 1)`)
    pub const EASE_OUT: Self = Self::from_raw(0, 0, 580_000, 1_000_000);
    /// `ease-in-out` (`cubic-bezier(0.42, 0, 0.58, 1)`)
    pub const EASE_IN_OUT: Self = Self::from_raw(420_000, 0, 580_000, 1_000_000);

    /// 从四个百万分之一原始整数控制点构造定点贝塞尔缓动。
    #[must_use]
    pub const fn from_raw(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        Self {
            x1: FixedFactor::from_raw(x1),
            y1: FixedFactor::from_raw(y1),
            x2: FixedFactor::from_raw(x2),
            y2: FixedFactor::from_raw(y2),
        }
    }

    /// 从四个浮点控制点构造定点贝塞尔缓动。
    #[must_use]
    pub fn from_f64(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        Self {
            x1: FixedFactor::from_f64(x1),
            y1: FixedFactor::from_f64(y1),
            x2: FixedFactor::from_f64(x2),
            y2: FixedFactor::from_f64(y2),
        }
    }
}

impl Default for TransitionEasing {
    fn default() -> Self {
        Self::EASE
    }
}

/// S01 `transition-property` 的绘制过渡目标位掩码。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TransitionPropertyMask(u16);

impl TransitionPropertyMask {
    /// `none`（不启用任何属性过渡）。
    pub const NONE: Self = Self(0);
    /// `color`
    pub const COLOR: Self = Self(1 << 0);
    /// `background-color`
    pub const BACKGROUND_COLOR: Self = Self(1 << 1);
    /// `border-color`
    pub const BORDER_COLOR: Self = Self(1 << 2);
    /// `outline-color`
    pub const OUTLINE_COLOR: Self = Self(1 << 3);
    /// `text-decoration-color`
    pub const TEXT_DECORATION_COLOR: Self = Self(1 << 4);
    /// `fill`
    pub const FILL: Self = Self(1 << 5);
    /// `stroke`
    pub const STROKE: Self = Self(1 << 6);
    /// `opacity`
    pub const OPACITY: Self = Self(1 << 7);
    /// `border-radius`
    pub const BORDER_RADIUS: Self = Self(1 << 8);
    /// `box-shadow`
    pub const BOX_SHADOW: Self = Self(1 << 9);
    /// `transform` / `translate` / `scale` / `rotate`
    pub const TRANSFORM: Self = Self(1 << 10);
    /// 全部 S01 绘制过渡属性（CSS `all` 初始值）。
    pub const ALL: Self = Self((1 << 11) - 1);

    /// 按位合并两个掩码。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 是否包含指定目标位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0 && other.0 != 0
    }

    /// 是否为空（`none`）。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 将单个 CSS 属性名映射到对应的 S01 绘制过渡位。
    #[must_use]
    pub fn from_css_property_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "all" => Self::ALL,
            "none" => Self::NONE,
            "color" => Self::COLOR,
            "background-color" => Self::BACKGROUND_COLOR,
            "border-color" => Self::BORDER_COLOR,
            "outline-color" => Self::OUTLINE_COLOR,
            "text-decoration-color" => Self::TEXT_DECORATION_COLOR,
            "fill" => Self::FILL,
            "stroke" => Self::STROKE,
            "opacity" => Self::OPACITY,
            "border-radius" => Self::BORDER_RADIUS,
            "box-shadow" => Self::BOX_SHADOW,
            "transform" | "translate" | "scale" | "rotate" => Self::TRANSFORM,
            _ => Self::NONE,
        }
    }
}

impl Default for TransitionPropertyMask {
    fn default() -> Self {
        Self::ALL
    }
}

/// S01 支持的内置循环动画名称。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BuiltinAnimationVal {
    /// 无动画或非常规内置循环动画。
    #[default]
    None,
    /// `spin`（连续旋转）。
    Spin,
    /// `pulse`（呼吸透明度）。
    Pulse,
}

/// 面向渲染器类型化字段的 `<length-percentage>` 求值：线性 `PxPercent` 始终落为内联 `Calc`，
/// 绝不因超大百分比向全局 `MATH_LENGTHS` 驻留精确文本节点；仅真正的非线性延迟数学节点入池。
pub(crate) fn eval_typed_lp(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
) -> Option<LengthPercentage> {
    let is_calc = matches!(value, CssValue::Calc(_));
    match eval_css_qty(value, ctx)? {
        EvalQty::Px(px) => {
            if non_negative && px < 0.0 && !is_calc {
                return None;
            }
            let v = if non_negative { px.max(0.0) } else { px };
            Some(LengthPercentage::Px(FixedPx::from_f64_px(v)))
        }
        EvalQty::Number(0.0) if !is_calc => Some(LengthPercentage::Px(FixedPx::ZERO)),
        EvalQty::Percent(pct) => {
            if non_negative && pct < 0.0 && !is_calc {
                return None;
            }
            let v = if non_negative { pct.max(0.0) } else { pct };
            Some(LengthPercentage::Percent(FixedPercent::from_f64_percent(v)))
        }
        EvalQty::PxPercent { px, pct } => Some(LengthPercentage::Calc {
            percent: FixedPercent::from_f64_percent(pct),
            px: FixedPx::from_f64_px(px),
        }),
        EvalQty::DeferredMath(node) => {
            let final_node = if non_negative {
                DeferredMathNode::ClampNonNegative(Box::new(node))
            } else {
                node
            };
            MathLengthId::try_intern(final_node).map(LengthPercentage::Math)
        }
        _ => None,
    }
}

/// 从已解析的 `object-position` `CssValue` 直接求值类型化坐标（与 `eval_object_position_value` 同源）。
pub(crate) fn eval_object_position_typed(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<ObjectPositionVal> {
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let (x_val, y_val) = normalize_object_pos_axes(items)?;
    let x = eval_typed_lp(&x_val, calc_ctx, false)?;
    let y = eval_typed_lp(&y_val, calc_ctx, false)?;
    Some(ObjectPositionVal { x, y })
}

fn normalize_object_pos_axes(items: &[CssValue]) -> Option<(CssValue, CssValue)> {
    let kw_lower = |v: &CssValue| -> Option<String> {
        match v {
            CssValue::Ident(s) => Some(s.to_ascii_lowercase()),
            _ => None,
        }
    };
    let to_pct = |p: f64| CssValue::Percentage(p);
    let edge_to_val = |kw: &str| -> Option<(bool, CssValue)> {
        match kw {
            "left" => Some((true, to_pct(0.0))),
            "right" => Some((true, to_pct(100.0))),
            "top" => Some((false, to_pct(0.0))),
            "bottom" => Some((false, to_pct(100.0))),
            _ => None,
        }
    };
    match items {
        [a] => match kw_lower(a).as_deref() {
            Some("left") => Some((to_pct(0.0), to_pct(50.0))),
            Some("right") => Some((to_pct(100.0), to_pct(50.0))),
            Some("top") => Some((to_pct(50.0), to_pct(0.0))),
            Some("bottom") => Some((to_pct(50.0), to_pct(100.0))),
            Some("center") => Some((to_pct(50.0), to_pct(50.0))),
            _ => Some((a.clone(), to_pct(50.0))),
        },
        [a, b] => {
            let ka = kw_lower(a);
            let kb = kw_lower(b);
            let ea = ka.as_deref().and_then(edge_to_val);
            let eb = kb.as_deref().and_then(edge_to_val);
            match (ea, eb) {
                (Some((true, xv)), Some((false, yv))) => Some((xv, yv)),
                (Some((false, yv)), Some((true, xv))) => Some((xv, yv)),
                (Some((true, xv)), None) if kb.as_deref() == Some("center") => {
                    Some((xv, to_pct(50.0)))
                }
                (Some((true, xv)), None) => Some((xv, b.clone())),
                (Some((false, yv)), None) if kb.as_deref() == Some("center") => {
                    Some((to_pct(50.0), yv))
                }
                (None, Some((true, xv))) if ka.as_deref() == Some("center") => {
                    Some((xv, to_pct(50.0)))
                }
                (None, Some((false, yv))) if ka.as_deref() == Some("center") => {
                    Some((to_pct(50.0), yv))
                }
                (None, Some((false, yv))) => Some((a.clone(), yv)),
                (None, None) => {
                    let xv = if ka.as_deref() == Some("center") {
                        to_pct(50.0)
                    } else {
                        a.clone()
                    };
                    let yv = if kb.as_deref() == Some("center") {
                        to_pct(50.0)
                    } else {
                        b.clone()
                    };
                    Some((xv, yv))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn eval_grid_breadth_typed(v: &CssValue, ctx: &CalcContext) -> Option<GridTrackBreadth> {
    match v {
        CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
            "auto" => Some(GridTrackBreadth::Auto),
            "min-content" => Some(GridTrackBreadth::MinContent),
            "max-content" => Some(GridTrackBreadth::MaxContent),
            _ => None,
        },
        CssValue::Dimension {
            value,
            unit: Unit::Fr,
        } if value.is_finite() && *value >= 0.0 => {
            Some(GridTrackBreadth::Fr(FixedFactor::from_f64(*value)))
        }
        _ => {
            let lp = eval_typed_lp(v, ctx, true)?;
            Some(match lp {
                LengthPercentage::Px(px) => GridTrackBreadth::Px(px),
                LengthPercentage::Percent(pct) => GridTrackBreadth::Percent(pct),
                LengthPercentage::Calc { percent, px } => GridTrackBreadth::Calc { percent, px },
                LengthPercentage::Math(id) => GridTrackBreadth::Math(id),
            })
        }
    }
}

fn eval_grid_track_size_typed(v: &CssValue, ctx: &CalcContext) -> Option<GridTrackSize> {
    if let CssValue::Function { name, args } = v {
        let lower = name.to_ascii_lowercase();
        if lower == "minmax" && args.len() == 2 {
            let min = eval_grid_breadth_typed(&args[0], ctx)?;
            let max = eval_grid_breadth_typed(&args[1], ctx)?;
            return Some(GridTrackSize::MinMax(min, max));
        }
        if lower == "fit-content" && args.len() == 1 {
            let lp = eval_typed_lp(&args[0], ctx, true)?;
            return Some(GridTrackSize::FitContent(lp));
        }
    }
    eval_grid_breadth_typed(v, ctx).map(GridTrackSize::Breadth)
}

fn extract_bracket_line_names(inner: &CssValue) -> Vec<Arc<str>> {
    if matches!(inner, CssValue::Empty) {
        return Vec::new();
    }
    let items: &[CssValue] = match inner {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    items
        .iter()
        .filter_map(|it| super::value::extract_custom_ident_excluding(it, &["auto", "span"]))
        .map(Arc::<str>::from)
        .collect()
}

/// 类型化 `grid-template-columns` / `grid-template-rows` 解析结果（轨道列表 + 可选按线位置对齐的具名线表）。
pub(crate) type TypedGridTemplate = (
    Option<Arc<[GridTrackEntry]>>,
    Option<Arc<[Arc<[Arc<str>]>]>>,
);

/// 从已解析的 `grid-template-columns`/`grid-template-rows` AST 求值类型化轨道与具名线表。
pub(crate) fn eval_grid_template_with_names_typed(
    value: &CssValue,
    ctx: &CalcContext,
) -> TypedGridTemplate {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return (None, None);
    }
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut out = Vec::with_capacity(items.len());
    let mut line_names: Vec<Vec<Arc<str>>> = vec![Vec::new()];
    let mut any_named_line = false;
    for item in items {
        if let CssValue::BracketBlock(inner) = item {
            let names = extract_bracket_line_names(inner);
            if !names.is_empty() {
                any_named_line = true;
                if let Some(slot) = line_names.last_mut() {
                    slot.extend(names);
                }
            }
            continue;
        }
        if let CssValue::Function { name, args } = item
            && name.eq_ignore_ascii_case("repeat")
            && args.len() == 2
        {
            let count = match &args[0] {
                CssValue::Ident(s) if s.eq_ignore_ascii_case("auto-fill") => {
                    GridRepeatCount::AutoFill
                }
                CssValue::Ident(s) if s.eq_ignore_ascii_case("auto-fit") => {
                    GridRepeatCount::AutoFit
                }
                other => {
                    let Some(n) = eval_integer(other, ctx) else {
                        return (None, None);
                    };
                    if n < 1 {
                        return (None, None);
                    }
                    GridRepeatCount::Count(u16::try_from(n).unwrap_or(u16::MAX))
                }
            };
            let track_items: &[CssValue] = match &args[1] {
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } => items.as_slice(),
                other => std::slice::from_ref(other),
            };
            let mut inner = Vec::with_capacity(track_items.len());
            let mut inner_names: Vec<Vec<Arc<str>>> = vec![Vec::new()];
            let mut inner_any_named = false;
            for t in track_items {
                if let CssValue::BracketBlock(blk) = t {
                    let names = extract_bracket_line_names(blk);
                    if !names.is_empty() {
                        inner_any_named = true;
                        if let Some(slot) = inner_names.last_mut() {
                            slot.extend(names);
                        }
                    }
                    continue;
                }
                let Some(track_size) = eval_grid_track_size_typed(t, ctx) else {
                    return (None, None);
                };
                inner.push(track_size);
                inner_names.push(Vec::new());
            }
            if inner.is_empty() {
                return (None, None);
            }
            let packed_inner_names: Arc<[Arc<[Arc<str>]>]> = if inner_any_named {
                any_named_line = true;
                Arc::from(
                    inner_names
                        .into_iter()
                        .map(Arc::<[Arc<str>]>::from)
                        .collect::<Vec<_>>(),
                )
            } else {
                Arc::from([])
            };
            out.push(GridTrackEntry::Repeat {
                count,
                tracks: Arc::from(inner),
                line_names: packed_inner_names,
            });
            line_names.push(Vec::new());
            continue;
        }
        let Some(track_size) = eval_grid_track_size_typed(item, ctx) else {
            return (None, None);
        };
        out.push(GridTrackEntry::Single(track_size));
        line_names.push(Vec::new());
    }
    if out.is_empty() {
        return (None, None);
    }
    let packed_names = any_named_line.then(|| {
        Arc::from(
            line_names
                .into_iter()
                .map(Arc::<[Arc<str>]>::from)
                .collect::<Vec<_>>(),
        )
    });
    (Some(Arc::from(out)), packed_names)
}

/// 从已解析的 `grid-auto-columns`/`grid-auto-rows` AST 求值类型化轨道列表。
pub(crate) fn eval_grid_auto_tracks_typed(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<Arc<[GridTrackSize]>> {
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(eval_grid_track_size_typed(item, ctx)?);
    }
    if out.len() == 1 && out[0] == GridTrackSize::Breadth(GridTrackBreadth::Auto) {
        return None;
    }
    (!out.is_empty()).then(|| Arc::from(out))
}

/// 从已解析的 `grid-{column,row}-{start,end}` AST 求值类型化线定位（含具名线与具名区域）。
pub(crate) fn eval_grid_line_typed(value: &CssValue, ctx: &CalcContext) -> GridLinePlacement {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
        return GridLinePlacement::Auto;
    }
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut is_span = false;
    let mut number: Option<i32> = None;
    let mut ident: Option<Arc<str>> = None;
    for item in items {
        if matches!(item, CssValue::Ident(s) if s.eq_ignore_ascii_case("span")) {
            is_span = true;
        } else if let Some(n) = eval_integer(item, ctx) {
            number = Some(n);
        } else if let Some(name) =
            super::value::extract_custom_ident_excluding(item, &["auto", "span"])
        {
            ident = Some(Arc::from(name));
        }
    }
    match (is_span, number, ident) {
        (true, Some(n), None) if n >= 1 => {
            GridLinePlacement::Span(u16::try_from(n).unwrap_or(u16::MAX))
        }
        (true, Some(n), Some(name)) if n >= 1 => {
            GridLinePlacement::NamedSpan(name, u16::try_from(n).unwrap_or(u16::MAX))
        }
        (true, None, Some(name)) => GridLinePlacement::NamedSpan(name, 0),
        (true, None, None) => GridLinePlacement::Span(1),
        (false, Some(n), None) if n != 0 => {
            GridLinePlacement::Line(n.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16)
        }
        (false, Some(n), Some(name)) if n != 0 => GridLinePlacement::NamedLine(
            name,
            n.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        ),
        (false, None, Some(name)) => GridLinePlacement::NamedLine(name, 0),
        _ => GridLinePlacement::Auto,
    }
}

/// 从已解析的 `transform` AST 求值 2D 操作列表（仅当全部函数均为 2D 平移/缩放/旋转时返回 `Some`）。
pub(crate) fn eval_transform_2d_ops(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<Arc<[Transform2dOp]>> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return None;
    }
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut ops = Vec::with_capacity(items.len());
    let zero_lp = LengthPercentage::Px(FixedPx::ZERO);
    for item in items {
        let CssValue::Function { name, args } = item else {
            return None;
        };
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "translate" => match args.as_slice() {
                [x] => {
                    let lx = eval_typed_lp(x, ctx, false)?;
                    ops.push(Transform2dOp::Translate(lx, zero_lp));
                }
                [x, y] => {
                    let lx = eval_typed_lp(x, ctx, false)?;
                    let ly = eval_typed_lp(y, ctx, false)?;
                    ops.push(Transform2dOp::Translate(lx, ly));
                }
                _ => return None,
            },
            "translatex" => {
                let [x] = args.as_slice() else {
                    return None;
                };
                let lx = eval_typed_lp(x, ctx, false)?;
                ops.push(Transform2dOp::Translate(lx, zero_lp));
            }
            "translatey" => {
                let [y] = args.as_slice() else {
                    return None;
                };
                let ly = eval_typed_lp(y, ctx, false)?;
                ops.push(Transform2dOp::Translate(zero_lp, ly));
            }
            "scale" => {
                let eval_factor = |arg: &CssValue| -> Option<FixedFactor> {
                    match eval_css_qty(arg, ctx)? {
                        EvalQty::Number(n) => Some(FixedFactor::from_f64(n)),
                        EvalQty::Percent(p) => Some(FixedFactor::from_f64(p / 100.0)),
                        _ => None,
                    }
                };
                match args.as_slice() {
                    [s] => {
                        let f = eval_factor(s)?;
                        ops.push(Transform2dOp::Scale(f, f));
                    }
                    [sx, sy] => {
                        ops.push(Transform2dOp::Scale(eval_factor(sx)?, eval_factor(sy)?));
                    }
                    _ => return None,
                }
            }
            "scalex" => {
                let [s] = args.as_slice() else {
                    return None;
                };
                let f = match eval_css_qty(s, ctx)? {
                    EvalQty::Number(n) => FixedFactor::from_f64(n),
                    EvalQty::Percent(p) => FixedFactor::from_f64(p / 100.0),
                    _ => return None,
                };
                ops.push(Transform2dOp::Scale(f, FixedFactor::ONE));
            }
            "scaley" => {
                let [s] = args.as_slice() else {
                    return None;
                };
                let f = match eval_css_qty(s, ctx)? {
                    EvalQty::Number(n) => FixedFactor::from_f64(n),
                    EvalQty::Percent(p) => FixedFactor::from_f64(p / 100.0),
                    _ => return None,
                };
                ops.push(Transform2dOp::Scale(FixedFactor::ONE, f));
            }
            "rotate" | "rotatez" => {
                let [a] = args.as_slice() else {
                    return None;
                };
                let deg = eval_angle_deg_f64(a, ctx, true)?;
                ops.push(Transform2dOp::Rotate(FixedDeg::from_f64_deg(deg)));
            }
            "skew" => match args.as_slice() {
                [ax] => {
                    let dx = eval_angle_deg_f64(ax, ctx, true)?;
                    ops.push(Transform2dOp::Skew(
                        FixedDeg::from_f64_deg(dx),
                        FixedDeg::ZERO,
                    ));
                }
                [ax, ay] => {
                    let dx = eval_angle_deg_f64(ax, ctx, true)?;
                    let dy = eval_angle_deg_f64(ay, ctx, true)?;
                    ops.push(Transform2dOp::Skew(
                        FixedDeg::from_f64_deg(dx),
                        FixedDeg::from_f64_deg(dy),
                    ));
                }
                _ => return None,
            },
            "skewx" => {
                let [ax] = args.as_slice() else {
                    return None;
                };
                let dx = eval_angle_deg_f64(ax, ctx, true)?;
                ops.push(Transform2dOp::Skew(
                    FixedDeg::from_f64_deg(dx),
                    FixedDeg::ZERO,
                ));
            }
            "skewy" => {
                let [ay] = args.as_slice() else {
                    return None;
                };
                let dy = eval_angle_deg_f64(ay, ctx, true)?;
                ops.push(Transform2dOp::Skew(
                    FixedDeg::ZERO,
                    FixedDeg::from_f64_deg(dy),
                ));
            }
            "matrix" => {
                let [a, b, c, d, e, f] = args.as_slice() else {
                    return None;
                };
                let num = |v: &CssValue| -> Option<f64> {
                    let n = eval_css_qty(v, ctx)?.to_number()?;
                    n.is_finite().then_some(n)
                };
                ops.push(Transform2dOp::Matrix {
                    a: FixedFactor::from_f64(num(a)?),
                    b: FixedFactor::from_f64(num(b)?),
                    c: FixedFactor::from_f64(num(c)?),
                    d: FixedFactor::from_f64(num(d)?),
                    e: FixedPx::from_f64_px(num(e)?),
                    f: FixedPx::from_f64_px(num(f)?),
                });
            }
            _ => return None,
        }
    }
    (!ops.is_empty()).then(|| Arc::from(ops))
}

/// 从已解析的 `transition-property` AST 提取 S01 绘制过渡目标位掩码。
pub(crate) fn eval_transition_property_mask(value: &CssValue) -> TransitionPropertyMask {
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut mask = TransitionPropertyMask::NONE;
    for item in items {
        if let CssValue::Ident(name) = item {
            mask = mask.union(TransitionPropertyMask::from_css_property_name(name));
        }
    }
    mask
}

/// 从已解析的 `transition-timing-function` AST 提取 S01 贝塞尔缓动控制点。
pub(crate) fn eval_transition_easing_typed(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<TransitionEasing> {
    let first = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.first()?,
        other => other,
    };
    match first {
        CssValue::Ident(kw) => match kw.to_ascii_lowercase().as_str() {
            "linear" => Some(TransitionEasing::LINEAR),
            "ease" => Some(TransitionEasing::EASE),
            "ease-in" => Some(TransitionEasing::EASE_IN),
            "ease-out" => Some(TransitionEasing::EASE_OUT),
            "ease-in-out" => Some(TransitionEasing::EASE_IN_OUT),
            _ => None,
        },
        CssValue::Function { name, args }
            if name.eq_ignore_ascii_case("cubic-bezier") && args.len() == 4 =>
        {
            let num = |v: &CssValue| -> Option<f64> {
                match eval_css_qty(v, ctx)? {
                    EvalQty::Number(n) if n.is_finite() => Some(n),
                    _ => None,
                }
            };
            let x1 = num(&args[0])?;
            let y1 = num(&args[1])?;
            let x2 = num(&args[2])?;
            let y2 = num(&args[3])?;
            if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
                return None;
            }
            Some(TransitionEasing::from_f64(x1, y1, x2, y2))
        }
        _ => None,
    }
}

/// 从已解析的 `animation-name` AST 提取 S01 内置循环动画标识。
pub(crate) fn eval_builtin_animation_name(value: &CssValue) -> BuiltinAnimationVal {
    let first = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => match items.first() {
            Some(it) => it,
            None => return BuiltinAnimationVal::None,
        },
        other => other,
    };
    match first {
        CssValue::Ident(name) if name == "spin" => BuiltinAnimationVal::Spin,
        CssValue::Ident(name) if name == "pulse" => BuiltinAnimationVal::Pulse,
        _ => BuiltinAnimationVal::None,
    }
}

#[allow(dead_code)]
pub(crate) fn eval_px_opt(value: &CssValue, ctx: &CalcContext) -> Option<FixedPx> {
    eval_length_px(value, ctx).map(FixedPx::from_f64_px)
}

/// `-webkit-box-orient` 计算值枚举，决定旧式 `display: -webkit-box` 的排列轴向与截断生效条件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WebkitBoxOrientVal {
    /// 水平排列子盒（默认值）。
    #[default]
    Horizontal,
    /// 垂直堆叠子盒（与 `-webkit-line-clamp` 配合激活多行截断）。
    Vertical,
    /// 沿行内轴排列（当前写入模式下等价于水平）。
    InlineAxis,
    /// 沿块轴排列（当前写入模式下等价于垂直）。
    BlockAxis,
}

impl WebkitBoxOrientVal {
    /// 返回规范 CSS 序列化关键字。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
            Self::InlineAxis => "inline-axis",
            Self::BlockAxis => "block-axis",
        }
    }
}

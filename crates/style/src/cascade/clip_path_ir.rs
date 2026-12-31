//! `clip-path` 类型化计算值（[`ClipPathVal`]）与单源 SVG 路径数据解析器。
//!
//! 在 resolve 阶段一次性把合法的桌面 `<geometry-box>` 与 `<basic-shape>`（含 `path("...")`
//! SVG 路径数据）求值为零浮点、确定性 `Eq + Hash` 的类型化结构，使渲染、命中、裁剪与
//! UIA 边界消费方在帧路径上彻底免除 CSS/SVG 字符串重解析。

use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::calc_eval::CalcContext;
use super::computed::{ComputedStyle, ObjectPositionVal};
use super::property::StandardProperty;
use super::resolve_apply::AppliedOutcome;
use super::resolve_apply_bg::eval_single_bg_position_axis;
use super::resolve_apply_eval::{eval_lp, eval_lp_or_auto, set_eff_opt, set_eff_str};
use super::resolve_format_fx::format_clip_path;
use super::shorthand_bg_font::normalize_position_strict;
use super::types::{FixedPercent, FixedPx, LengthPercentage, LengthPercentageOrAuto};

/// CSS Masking 1 桌面几何参考盒（`<geometry-box>` 桌面子集）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipGeometryBox {
    /// `margin-box`
    MarginBox,
    /// `border-box`（`<basic-shape>` 缺省参考盒）
    #[default]
    BorderBox,
    /// `padding-box`
    PaddingBox,
    /// `content-box`
    ContentBox,
}

/// CSS Shapes 1 填充环绕规则（用于 `polygon()` 与 `path()`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipFillRule {
    /// `nonzero`（默认非零环绕规则）
    #[default]
    NonZero,
    /// `evenodd`（奇偶环绕规则）
    EvenOdd,
}

/// CSS Shapes 1 `<shape-radius>`（用于 `circle()` 与 `ellipse()`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipShapeRadius {
    /// `closest-side`（默认值）
    #[default]
    ClosestSide,
    /// `farthest-side`
    FarthestSide,
    /// 显式非负长度或百分比（渲染期按形状参考维度展开并再次钳制非负）。
    Length(LengthPercentage),
}

/// `inset()` / `xywh()` / `rect()` 的可选 `round <border-radius>` 四角椭圆半径。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClipRoundRadii {
    /// 左上角 `(rx, ry)`。
    pub top_left: (LengthPercentage, LengthPercentage),
    /// 右上角 `(rx, ry)`。
    pub top_right: (LengthPercentage, LengthPercentage),
    /// 右下角 `(rx, ry)`。
    pub bottom_right: (LengthPercentage, LengthPercentage),
    /// 左下角 `(rx, ry)`。
    pub bottom_left: (LengthPercentage, LengthPercentage),
}

/// 确定性有限 2D 路径坐标（按 IEEE-754 位表示存储，规范化 `-0.0` 为 `+0.0`，拒绝 `NaN`/`±∞`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClipCoord(u64);

impl ClipCoord {
    /// 零坐标 `0.0`。
    pub const ZERO: Self = Self(0);

    /// 从有限 `f64` 构造；非有限值返回 `None`。
    #[must_use]
    pub fn from_f64(v: f64) -> Option<Self> {
        if !v.is_finite() {
            return None;
        }
        let canon = if v == 0.0 { 0.0 } else { v };
        Some(Self(canon.to_bits()))
    }

    /// 还原为 `f64`。
    #[must_use]
    pub const fn to_f64(self) -> f64 {
        f64::from_bits(self.0)
    }

    /// 还原为 `f32`。
    #[must_use]
    pub fn to_f32(self) -> f32 {
        self.to_f64() as f32
    }
}

/// 预解析为绝对坐标的 SVG 2 路径段（供 `clip-path: path(...)` 零解析构路）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipPathSegment {
    /// 移动到 `(x, y)` 并开启新子路径。
    MoveTo {
        /// 目标 X 坐标（CSS 像素）。
        x: ClipCoord,
        /// 目标 Y 坐标（CSS 像素）。
        y: ClipCoord,
    },
    /// 直线段到 `(x, y)`。
    LineTo {
        /// 终点 X 坐标（CSS 像素）。
        x: ClipCoord,
        /// 终点 Y 坐标（CSS 像素）。
        y: ClipCoord,
    },
    /// 二次贝塞尔曲线段。
    QuadTo {
        /// 控制点 X 坐标。
        cx: ClipCoord,
        /// 控制点 Y 坐标。
        cy: ClipCoord,
        /// 终点 X 坐标。
        x: ClipCoord,
        /// 终点 Y 坐标。
        y: ClipCoord,
    },
    /// 三次贝塞尔曲线段。
    CubicTo {
        /// 第一控制点 X 坐标。
        c1x: ClipCoord,
        /// 第一控制点 Y 坐标。
        c1y: ClipCoord,
        /// 第二控制点 X 坐标。
        c2x: ClipCoord,
        /// 第二控制点 Y 坐标。
        c2y: ClipCoord,
        /// 终点 X 坐标。
        x: ClipCoord,
        /// 终点 Y 坐标。
        y: ClipCoord,
    },
    /// SVG 椭圆弧段（终点参数化，渲染期直接按 SVG 2 F.6.5/F.6.6 转为三次贝塞尔）。
    ArcTo {
        /// X 轴半径。
        rx: ClipCoord,
        /// Y 轴半径。
        ry: ClipCoord,
        /// X 轴旋转角（度）。
        x_axis_rotation_deg: ClipCoord,
        /// 大弧标志位。
        large_arc: bool,
        /// 顺时针扫掠标志位。
        sweep: bool,
        /// 终点 X 坐标。
        x: ClipCoord,
        /// 终点 Y 坐标。
        y: ClipCoord,
    },
    /// 闭合当前子路径（回到子路径起点）。
    Close,
}

/// CSS Shapes 1 `<basic-shape>` 类型化表示。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClipBasicShape {
    /// `inset(top right bottom left [round ...])`
    Inset {
        /// 上内缩偏移。
        top: LengthPercentage,
        /// 右内缩偏移。
        right: LengthPercentage,
        /// 下内缩偏移。
        bottom: LengthPercentage,
        /// 左内缩偏移。
        left: LengthPercentage,
        /// 可选圆角。
        round: Option<ClipRoundRadii>,
    },
    /// `xywh(x y width height [round ...])`
    Xywh {
        /// 左上角 X 偏移。
        x: LengthPercentage,
        /// 左上角 Y 偏移。
        y: LengthPercentage,
        /// 宽度（渲染期对动态 `calc()` 再次钳制 `>= 0`）。
        width: LengthPercentage,
        /// 高度（渲染期对动态 `calc()` 再次钳制 `>= 0`）。
        height: LengthPercentage,
        /// 可选圆角。
        round: Option<ClipRoundRadii>,
    },
    /// `rect(top right bottom left [round ...])`
    Rect {
        /// 上边距离参考盒顶边偏移（`Auto` = `0%`）。
        top: LengthPercentageOrAuto,
        /// 右边距离参考盒左边偏移（`Auto` = `100%`）。
        right: LengthPercentageOrAuto,
        /// 下边距离参考盒顶边偏移（`Auto` = `100%`）。
        bottom: LengthPercentageOrAuto,
        /// 左边距离参考盒左边偏移（`Auto` = `0%`）。
        left: LengthPercentageOrAuto,
        /// 可选圆角。
        round: Option<ClipRoundRadii>,
    },
    /// `circle([radius] [at position])`
    Circle {
        /// 半径（默认 `ClosestSide`）。
        radius: ClipShapeRadius,
        /// 圆心（默认 `50% 50%`）。
        center: ObjectPositionVal,
    },
    /// `ellipse([rx ry] [at position])`
    Ellipse {
        /// 水平半径（默认 `ClosestSide`）。
        rx: ClipShapeRadius,
        /// 垂直半径（默认 `ClosestSide`）。
        ry: ClipShapeRadius,
        /// 中心（默认 `50% 50%`）。
        center: ObjectPositionVal,
    },
    /// `polygon([fill-rule,] x1 y1, ...)`
    Polygon {
        /// 填充规则（默认 `NonZero`）。
        fill_rule: ClipFillRule,
        /// 顶点坐标序列。
        points: Arc<[(LengthPercentage, LengthPercentage)]>,
    },
    /// `path([fill-rule,] "<svg-path-data>")`
    Path {
        /// 填充规则（默认 `NonZero`）。
        fill_rule: ClipFillRule,
        /// 预解析的绝对坐标路径段序列。
        segments: Arc<[ClipPathSegment]>,
    },
}

/// 类型化 `clip-path` 计算值。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClipPathVal {
    /// 参考盒（未显式声明 `<geometry-box>` 时缺省为 [`ClipGeometryBox::BorderBox`]）。
    pub reference_box: ClipGeometryBox,
    /// 可选基础几何形状；`None` 表示直接按 `reference_box` 盒轮廓（含对应圆角）裁剪。
    pub shape: Option<ClipBasicShape>,
}

fn space_slice(v: &CssValue) -> &[CssValue] {
    match v {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    }
}

fn parse_desktop_geometry_box(s: &str) -> Option<ClipGeometryBox> {
    if s.eq_ignore_ascii_case("margin-box") {
        Some(ClipGeometryBox::MarginBox)
    } else if s.eq_ignore_ascii_case("border-box") {
        Some(ClipGeometryBox::BorderBox)
    } else if s.eq_ignore_ascii_case("padding-box") {
        Some(ClipGeometryBox::PaddingBox)
    } else if s.eq_ignore_ascii_case("content-box") {
        Some(ClipGeometryBox::ContentBox)
    } else {
        None
    }
}

fn expand_box_4<T: Copy>(vals: &[T]) -> Option<[T; 4]> {
    match *vals {
        [a] => Some([a, a, a, a]),
        [a, b] => Some([a, b, a, b]),
        [a, b, c] => Some([a, b, c, b]),
        [a, b, c, d] => Some([a, b, c, d]),
        _ => None,
    }
}

fn eval_round_side(items: &[CssValue], ctx: &CalcContext) -> Option<[LengthPercentage; 4]> {
    if items.is_empty() || items.len() > 4 {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        out.push(eval_lp(v, ctx, true)?.0);
    }
    expand_box_4(&out)
}

fn is_zero_lp(lp: LengthPercentage) -> bool {
    lp == LengthPercentage::Px(FixedPx::ZERO)
}

fn eval_round_radii(items: &[CssValue], ctx: &CalcContext) -> Option<Option<ClipRoundRadii>> {
    if items.is_empty() {
        return None;
    }
    let (hx, hy) = if let Some(slash) = items.iter().position(|v| matches!(v, CssValue::Delim('/')))
    {
        let lhs = eval_round_side(&items[..slash], ctx)?;
        let rhs = eval_round_side(&items[slash + 1..], ctx)?;
        (lhs, rhs)
    } else if let [
        CssValue::Ratio {
            numerator,
            denominator,
        },
    ] = items
    {
        if *numerator == 0.0 && *denominator == 0.0 {
            let z = [LengthPercentage::Px(FixedPx::ZERO); 4];
            (z, z)
        } else {
            return None;
        }
    } else {
        let lhs = eval_round_side(items, ctx)?;
        (lhs, lhs)
    };
    if hx.iter().all(|&v| is_zero_lp(v)) && hy.iter().all(|&v| is_zero_lp(v)) {
        return Some(None);
    }
    Some(Some(ClipRoundRadii {
        top_left: (hx[0], hy[0]),
        top_right: (hx[1], hy[1]),
        bottom_right: (hx[2], hy[2]),
        bottom_left: (hx[3], hy[3]),
    }))
}

fn eval_shape_radius(v: &CssValue, ctx: &CalcContext) -> Option<ClipShapeRadius> {
    if let CssValue::Ident(s) = v {
        if s.eq_ignore_ascii_case("closest-side") {
            return Some(ClipShapeRadius::ClosestSide);
        }
        if s.eq_ignore_ascii_case("farthest-side") {
            return Some(ClipShapeRadius::FarthestSide);
        }
        return None;
    }
    Some(ClipShapeRadius::Length(eval_lp(v, ctx, true)?.0))
}

fn default_center() -> ObjectPositionVal {
    let half = LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0));
    ObjectPositionVal { x: half, y: half }
}

fn eval_shape_center(pos_items: &[CssValue], ctx: &CalcContext) -> Option<ObjectPositionVal> {
    let (xv, yv) = normalize_position_strict(pos_items)?;
    let (x, _) = eval_single_bg_position_axis(&xv, ctx, true)?;
    let (y, _) = eval_single_bg_position_axis(&yv, ctx, false)?;
    Some(ObjectPositionVal { x, y })
}

fn eval_basic_shape(name: &str, args: &[CssValue], ctx: &CalcContext) -> Option<ClipBasicShape> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "inset" | "xywh" | "rect" => {
            if args.len() != 1 || matches!(args[0], CssValue::Empty) {
                return None;
            }
            let items = space_slice(&args[0]);
            let round_pos = items
                .iter()
                .position(|v| matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("round")));
            let (head, round) = match round_pos {
                Some(idx) => (&items[..idx], eval_round_radii(&items[idx + 1..], ctx)?),
                None => (items, None),
            };
            match lower.as_str() {
                "inset" => {
                    if head.is_empty() || head.len() > 4 {
                        return None;
                    }
                    let mut vals = Vec::with_capacity(head.len());
                    for v in head {
                        vals.push(eval_lp(v, ctx, false)?.0);
                    }
                    let [top, right, bottom, left] = expand_box_4(&vals)?;
                    Some(ClipBasicShape::Inset {
                        top,
                        right,
                        bottom,
                        left,
                        round,
                    })
                }
                "xywh" => {
                    if head.len() != 4 {
                        return None;
                    }
                    Some(ClipBasicShape::Xywh {
                        x: eval_lp(&head[0], ctx, false)?.0,
                        y: eval_lp(&head[1], ctx, false)?.0,
                        width: eval_lp(&head[2], ctx, true)?.0,
                        height: eval_lp(&head[3], ctx, true)?.0,
                        round,
                    })
                }
                "rect" => {
                    if head.len() != 4 {
                        return None;
                    }
                    Some(ClipBasicShape::Rect {
                        top: eval_lp_or_auto(&head[0], ctx, false)?.0,
                        right: eval_lp_or_auto(&head[1], ctx, false)?.0,
                        bottom: eval_lp_or_auto(&head[2], ctx, false)?.0,
                        left: eval_lp_or_auto(&head[3], ctx, false)?.0,
                        round,
                    })
                }
                _ => None,
            }
        }
        "circle" | "ellipse" => {
            let is_ellipse = lower == "ellipse";
            if args.is_empty() || (args.len() == 1 && matches!(args[0], CssValue::Empty)) {
                let center = default_center();
                return Some(if is_ellipse {
                    ClipBasicShape::Ellipse {
                        rx: ClipShapeRadius::ClosestSide,
                        ry: ClipShapeRadius::ClosestSide,
                        center,
                    }
                } else {
                    ClipBasicShape::Circle {
                        radius: ClipShapeRadius::ClosestSide,
                        center,
                    }
                });
            }
            if args.len() != 1 {
                return None;
            }
            let items = space_slice(&args[0]);
            let at_pos = items
                .iter()
                .position(|v| matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("at")));
            let (radii, pos) = match at_pos {
                Some(idx) => (&items[..idx], Some(&items[idx + 1..])),
                None => (items, None),
            };
            let center = match pos {
                Some(p) => eval_shape_center(p, ctx)?,
                None => default_center(),
            };
            if is_ellipse {
                let (rx, ry) = match radii {
                    [] => (ClipShapeRadius::ClosestSide, ClipShapeRadius::ClosestSide),
                    [a, b] => (eval_shape_radius(a, ctx)?, eval_shape_radius(b, ctx)?),
                    _ => return None,
                };
                Some(ClipBasicShape::Ellipse { rx, ry, center })
            } else {
                let radius = match radii {
                    [] => ClipShapeRadius::ClosestSide,
                    [r] => eval_shape_radius(r, ctx)?,
                    _ => return None,
                };
                Some(ClipBasicShape::Circle { radius, center })
            }
        }
        "polygon" => {
            if args.is_empty() || (args.len() == 1 && matches!(args[0], CssValue::Empty)) {
                return None;
            }
            let (fill_rule, pts_slice) = if let Some(CssValue::Ident(s)) = args.first() {
                if s.eq_ignore_ascii_case("evenodd") {
                    (ClipFillRule::EvenOdd, &args[1..])
                } else if s.eq_ignore_ascii_case("nonzero") {
                    (ClipFillRule::NonZero, &args[1..])
                } else {
                    return None;
                }
            } else {
                (ClipFillRule::NonZero, args)
            };
            if pts_slice.is_empty() {
                return None;
            }
            let mut pts = Vec::with_capacity(pts_slice.len());
            for item in pts_slice {
                let xy = space_slice(item);
                if xy.len() != 2 {
                    return None;
                }
                pts.push((
                    eval_lp(&xy[0], ctx, false)?.0,
                    eval_lp(&xy[1], ctx, false)?.0,
                ));
            }
            Some(ClipBasicShape::Polygon {
                fill_rule,
                points: Arc::from(pts),
            })
        }
        "path" => {
            let (fill_rule, data) = match args {
                [CssValue::String(d)] => (ClipFillRule::NonZero, d.as_str()),
                [CssValue::Ident(rule), CssValue::String(d)] => {
                    let fr = if rule.eq_ignore_ascii_case("evenodd") {
                        ClipFillRule::EvenOdd
                    } else if rule.eq_ignore_ascii_case("nonzero") {
                        ClipFillRule::NonZero
                    } else {
                        return None;
                    };
                    (fr, d.as_str())
                }
                _ => return None,
            };
            let segments = parse_svg_path_data(data)?;
            Some(ClipBasicShape::Path {
                fill_rule,
                segments: Arc::from(segments),
            })
        }
        _ => None,
    }
}

/// 将已通过文法校验的 `clip-path` 计算值求值为类型化 [`ClipPathVal`]。
///
/// 对 `none`、`url()`、`shape()` 或 SVG 盒（`fill-box`/`stroke-box`/`view-box`）返回 `None`。
pub(super) fn eval_clip_path_val(value: &CssValue, ctx: &CalcContext) -> Option<ClipPathVal> {
    if let CssValue::Ident(s) = value {
        if s.eq_ignore_ascii_case("none") {
            return None;
        }
        let gbox = parse_desktop_geometry_box(s)?;
        return Some(ClipPathVal {
            reference_box: gbox,
            shape: None,
        });
    }
    let items = space_slice(value);
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let mut shape: Option<ClipBasicShape> = None;
    let mut gbox: Option<ClipGeometryBox> = None;
    for item in items {
        match item {
            CssValue::Ident(s) => {
                if gbox.is_some() {
                    return None;
                }
                gbox = Some(parse_desktop_geometry_box(s)?);
            }
            CssValue::Function { name, args } => {
                if shape.is_some() {
                    return None;
                }
                shape = Some(eval_basic_shape(name, args, ctx)?);
            }
            _ => return None,
        }
    }
    if shape.is_none() && gbox.is_none() {
        return None;
    }
    Some(ClipPathVal {
        reference_box: gbox.unwrap_or(ClipGeometryBox::BorderBox),
        shape,
    })
}

/// 将 `clip-path` 长手写入 [`ComputedStyle`]（同时维护规范 CSSOM 串与类型化 [`ClipPathVal`]）。
pub(super) fn apply_clip_path(
    style: &mut ComputedStyle,
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<AppliedOutcome> {
    if !super::decl_validate::is_valid_physical_longhand(StandardProperty::ClipPath, value, None) {
        return None;
    }
    let txt = format_clip_path(value, calc_ctx);
    let typed = eval_clip_path_val(value, calc_ctx).map(Arc::new);
    set_eff_str(style, &txt, "none", |e, x| e.clip_path = x);
    set_eff_opt(style, typed, |e, x| e.clip_path_val = x);
    Some(AppliedOutcome {
        color: None,
        css_text: txt,
    })
}

/// 单源 SVG 2 路径数据解析器：同步承担语法校验与绝对坐标段展开（要求以 `M`/`m` 起始）。
///
/// 供 `clip-path: path("...")` 与矢量图标（`zenui-render`）共用，保证单一路径文法事实源。
pub fn parse_svg_path_data(d: &str) -> Option<Vec<ClipPathSegment>> {
    let bytes = d.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;

    let skip_wsp = |p: &mut usize| {
        while *p < len && matches!(bytes[*p], b' ' | b'\t' | b'\n' | b'\r' | b'\x0C') {
            *p += 1;
        }
    };
    let skip_comma_wsp = |p: &mut usize| -> bool {
        skip_wsp(p);
        if *p < len && bytes[*p] == b',' {
            *p += 1;
            skip_wsp(p);
            true
        } else {
            false
        }
    };
    let read_flag = |p: &mut usize| -> Option<bool> {
        if *p < len && matches!(bytes[*p], b'0' | b'1') {
            let bit = bytes[*p] == b'1';
            *p += 1;
            Some(bit)
        } else {
            None
        }
    };
    let read_number = |p: &mut usize| -> Option<f64> {
        let start = *p;
        if *p < len && matches!(bytes[*p], b'+' | b'-') {
            *p += 1;
        }
        let mut digits = 0usize;
        while *p < len && bytes[*p].is_ascii_digit() {
            *p += 1;
            digits += 1;
        }
        if *p < len && bytes[*p] == b'.' {
            *p += 1;
            while *p < len && bytes[*p].is_ascii_digit() {
                *p += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            *p = start;
            return None;
        }
        if *p < len && matches!(bytes[*p], b'e' | b'E') {
            let exp_pos = *p;
            *p += 1;
            if *p < len && matches!(bytes[*p], b'+' | b'-') {
                *p += 1;
            }
            let mut exp_digits = 0usize;
            while *p < len && bytes[*p].is_ascii_digit() {
                *p += 1;
                exp_digits += 1;
            }
            if exp_digits == 0 {
                *p = exp_pos;
                return None;
            }
        }
        d[start..*p].parse::<f64>().ok().filter(|n| n.is_finite())
    };
    let is_cmd = |b: u8| {
        matches!(
            b,
            b'M' | b'm'
                | b'L'
                | b'l'
                | b'H'
                | b'h'
                | b'V'
                | b'v'
                | b'C'
                | b'c'
                | b'S'
                | b's'
                | b'Q'
                | b'q'
                | b'T'
                | b't'
                | b'A'
                | b'a'
                | b'Z'
                | b'z'
        )
    };

    skip_wsp(&mut pos);
    if pos >= len || !matches!(bytes[pos], b'M' | b'm') {
        return None;
    }

    let mut segments = Vec::new();
    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;
    let mut start_x = 0.0_f64;
    let mut start_y = 0.0_f64;
    let mut last_cubic_ctrl: Option<(f64, f64)> = None;
    let mut last_quad_ctrl: Option<(f64, f64)> = None;

    while pos < len {
        let cmd = bytes[pos];
        if !is_cmd(cmd) {
            return None;
        }
        pos += 1;
        skip_wsp(&mut pos);
        let arity = match cmd {
            b'Z' | b'z' => 0usize,
            b'H' | b'h' | b'V' | b'v' => 1,
            b'M' | b'm' | b'L' | b'l' | b'T' | b't' => 2,
            b'S' | b's' | b'Q' | b'q' => 4,
            b'C' | b'c' => 6,
            b'A' | b'a' => 7,
            _ => return None,
        };
        if arity == 0 {
            segments.push(ClipPathSegment::Close);
            cur_x = start_x;
            cur_y = start_y;
            last_cubic_ctrl = None;
            last_quad_ctrl = None;
            continue;
        }
        let is_rel = cmd.is_ascii_lowercase();
        let mut groups = 0usize;
        let mut nums = [0.0_f64; 7];
        let mut flags = [false; 2];

        loop {
            if groups > 0 {
                let had_comma = skip_comma_wsp(&mut pos);
                if pos >= len || is_cmd(bytes[pos]) {
                    if had_comma {
                        return None;
                    }
                    break;
                }
                if had_comma && pos < len && bytes[pos] == b',' {
                    return None;
                }
            }
            for arg_idx in 0..arity {
                if arg_idx > 0 {
                    let had_comma = skip_comma_wsp(&mut pos);
                    if had_comma && (pos >= len || bytes[pos] == b',') {
                        return None;
                    }
                }
                if arity == 7 && (arg_idx == 3 || arg_idx == 4) {
                    flags[arg_idx - 3] = read_flag(&mut pos)?;
                } else {
                    nums[arg_idx] = read_number(&mut pos)?;
                }
            }

            let bx = if is_rel { cur_x } else { 0.0 };
            let by = if is_rel { cur_y } else { 0.0 };

            match cmd {
                b'M' | b'm' => {
                    let nx = bx + nums[0];
                    let ny = by + nums[1];
                    let seg = if groups == 0 {
                        start_x = nx;
                        start_y = ny;
                        ClipPathSegment::MoveTo {
                            x: ClipCoord::from_f64(nx)?,
                            y: ClipCoord::from_f64(ny)?,
                        }
                    } else {
                        ClipPathSegment::LineTo {
                            x: ClipCoord::from_f64(nx)?,
                            y: ClipCoord::from_f64(ny)?,
                        }
                    };
                    segments.push(seg);
                    cur_x = nx;
                    cur_y = ny;
                    last_cubic_ctrl = None;
                    last_quad_ctrl = None;
                }
                b'L' | b'l' => {
                    let nx = bx + nums[0];
                    let ny = by + nums[1];
                    segments.push(ClipPathSegment::LineTo {
                        x: ClipCoord::from_f64(nx)?,
                        y: ClipCoord::from_f64(ny)?,
                    });
                    cur_x = nx;
                    cur_y = ny;
                    last_cubic_ctrl = None;
                    last_quad_ctrl = None;
                }
                b'H' | b'h' => {
                    let nx = bx + nums[0];
                    segments.push(ClipPathSegment::LineTo {
                        x: ClipCoord::from_f64(nx)?,
                        y: ClipCoord::from_f64(cur_y)?,
                    });
                    cur_x = nx;
                    last_cubic_ctrl = None;
                    last_quad_ctrl = None;
                }
                b'V' | b'v' => {
                    let ny = by + nums[0];
                    segments.push(ClipPathSegment::LineTo {
                        x: ClipCoord::from_f64(cur_x)?,
                        y: ClipCoord::from_f64(ny)?,
                    });
                    cur_y = ny;
                    last_cubic_ctrl = None;
                    last_quad_ctrl = None;
                }
                b'C' | b'c' => {
                    let (c1x, c1y) = (bx + nums[0], by + nums[1]);
                    let (c2x, c2y) = (bx + nums[2], by + nums[3]);
                    let (nx, ny) = (bx + nums[4], by + nums[5]);
                    segments.push(ClipPathSegment::CubicTo {
                        c1x: ClipCoord::from_f64(c1x)?,
                        c1y: ClipCoord::from_f64(c1y)?,
                        c2x: ClipCoord::from_f64(c2x)?,
                        c2y: ClipCoord::from_f64(c2y)?,
                        x: ClipCoord::from_f64(nx)?,
                        y: ClipCoord::from_f64(ny)?,
                    });
                    cur_x = nx;
                    cur_y = ny;
                    last_cubic_ctrl = Some((c2x, c2y));
                    last_quad_ctrl = None;
                }
                b'S' | b's' => {
                    let (c1x, c1y) = match last_cubic_ctrl {
                        Some((px, py)) => (2.0 * cur_x - px, 2.0 * cur_y - py),
                        None => (cur_x, cur_y),
                    };
                    let (c2x, c2y) = (bx + nums[0], by + nums[1]);
                    let (nx, ny) = (bx + nums[2], by + nums[3]);
                    segments.push(ClipPathSegment::CubicTo {
                        c1x: ClipCoord::from_f64(c1x)?,
                        c1y: ClipCoord::from_f64(c1y)?,
                        c2x: ClipCoord::from_f64(c2x)?,
                        c2y: ClipCoord::from_f64(c2y)?,
                        x: ClipCoord::from_f64(nx)?,
                        y: ClipCoord::from_f64(ny)?,
                    });
                    cur_x = nx;
                    cur_y = ny;
                    last_cubic_ctrl = Some((c2x, c2y));
                    last_quad_ctrl = None;
                }
                b'Q' | b'q' => {
                    let (cx, cy) = (bx + nums[0], by + nums[1]);
                    let (nx, ny) = (bx + nums[2], by + nums[3]);
                    segments.push(ClipPathSegment::QuadTo {
                        cx: ClipCoord::from_f64(cx)?,
                        cy: ClipCoord::from_f64(cy)?,
                        x: ClipCoord::from_f64(nx)?,
                        y: ClipCoord::from_f64(ny)?,
                    });
                    cur_x = nx;
                    cur_y = ny;
                    last_quad_ctrl = Some((cx, cy));
                    last_cubic_ctrl = None;
                }
                b'T' | b't' => {
                    let (cx, cy) = match last_quad_ctrl {
                        Some((px, py)) => (2.0 * cur_x - px, 2.0 * cur_y - py),
                        None => (cur_x, cur_y),
                    };
                    let (nx, ny) = (bx + nums[0], by + nums[1]);
                    segments.push(ClipPathSegment::QuadTo {
                        cx: ClipCoord::from_f64(cx)?,
                        cy: ClipCoord::from_f64(cy)?,
                        x: ClipCoord::from_f64(nx)?,
                        y: ClipCoord::from_f64(ny)?,
                    });
                    cur_x = nx;
                    cur_y = ny;
                    last_quad_ctrl = Some((cx, cy));
                    last_cubic_ctrl = None;
                }
                b'A' | b'a' => {
                    let (rx, ry, rot) = (nums[0].abs(), nums[1].abs(), nums[2]);
                    let (nx, ny) = (bx + nums[5], by + nums[6]);
                    segments.push(ClipPathSegment::ArcTo {
                        rx: ClipCoord::from_f64(rx)?,
                        ry: ClipCoord::from_f64(ry)?,
                        x_axis_rotation_deg: ClipCoord::from_f64(rot)?,
                        large_arc: flags[0],
                        sweep: flags[1],
                        x: ClipCoord::from_f64(nx)?,
                        y: ClipCoord::from_f64(ny)?,
                    });
                    cur_x = nx;
                    cur_y = ny;
                    last_cubic_ctrl = None;
                    last_quad_ctrl = None;
                }
                _ => return None,
            }

            groups += 1;
            if pos >= len {
                break;
            }
        }
        if groups == 0 {
            return None;
        }
    }
    Some(segments)
}

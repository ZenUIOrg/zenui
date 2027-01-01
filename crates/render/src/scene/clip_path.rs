//! `clip-path` 几何求值与精确点内判定（零帧路径 CSS/SVG 字符串解析）。
//!
//! 消费 `zenui_style::cascade::ClipPathVal`（已在 resolve 阶段类型化与展开 SVG 路径段），
//! 按元素本地参考盒（`border-box` / `padding-box` / `content-box` / `margin-box`）生成
//! `kurbo::BezPath`、环绕规则、本地包围盒与零面积判定，并向 `ClipTree` 命中测试提供
//! 解析/精确环绕点内判定。

use std::sync::Arc;

use vello_common::kurbo::{BezPath, Point as KurboPoint, Rect as KurboRect, Shape};
#[cfg(feature = "effects")]
use vello_common::kurbo::{Circle as KurboCircle, Ellipse as KurboEllipse, SvgArc, Vec2};
use vello_common::peniko::Fill;
#[cfg(feature = "effects")]
use zenui_style::cascade::{
    ClipBasicShape, ClipFillRule, ClipGeometryBox, ClipPathSegment, ClipPathVal, ClipRoundRadii,
    ClipShapeRadius, LengthPercentage, LengthPercentageOrAuto,
};

use crate::layout::geometry::{Point, Rect};
use crate::paint::CornerRadii;
#[cfg(feature = "effects")]
use crate::paint::build_rounded_rect_path;

use super::intersect_rect;
use super::paint_visuals::PaintVisuals;
use super::property_tree::{ClipId, ClipShape, ClipTree, TransformId, TransformTree};
use super::style::ResolvedStyle;

/// 精确本地点内判定快路径（与 `path` 同源，避免常见几何形状在命中热路径上做路径求交）。
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(feature = "effects"), allow(dead_code))]
enum ClipExactShape {
    Empty,
    Rect(Rect),
    RoundedRect { rect: Rect, radii: CornerRadii },
    Circle { cx: f64, cy: f64, r: f64 },
    Ellipse { cx: f64, cy: f64, rx: f64, ry: f64 },
    Path,
}

/// 在元素本地坐标系（边框盒左上角为 `(0, 0)`）求值完成的 `clip-path` 几何。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResolvedClipPath {
    /// 供 `vello_gpu` 裁剪或 `push_layer` 直接提交的本地矢量路径。
    pub(crate) path: BezPath,
    /// `Fill::NonZero` 或 `Fill::EvenOdd`（`polygon(evenodd, ...)` / `path(evenodd, ...)`）。
    pub(crate) fill_rule: Fill,
    /// 本地坐标系下的紧致轴对齐包围盒（退化或零面积时宽高为 `0.0`）。
    pub(crate) bounds: Rect,
    /// 形状是否为空或零面积（如 Tailwind `sr-only` 的 `inset(50%)`、`circle(0)` 或少于 3 顶点的多边形）。
    pub(crate) is_empty: bool,
    exact: ClipExactShape,
}

impl ResolvedClipPath {
    #[cfg(feature = "effects")]
    fn empty(fill_rule: Fill) -> Self {
        Self {
            path: BezPath::new(),
            fill_rule,
            bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            is_empty: true,
            exact: ClipExactShape::Empty,
        }
    }

    /// 判定元素本地坐标点 `pt` 是否落在 `clip-path` 裁剪区域内。
    pub(crate) fn contains_local(&self, pt: Point) -> bool {
        if self.is_empty || !pt.x.is_finite() || !pt.y.is_finite() {
            return false;
        }
        match self.exact {
            ClipExactShape::Empty => false,
            ClipExactShape::Rect(r) => rect_contains(r, pt),
            ClipExactShape::RoundedRect { rect, radii } => rounded_rect_contains(rect, radii, pt),
            ClipExactShape::Circle { cx, cy, r } => {
                let dx = f64::from(pt.x) - cx;
                let dy = f64::from(pt.y) - cy;
                dx * dx + dy * dy <= r * r
            }
            ClipExactShape::Ellipse { cx, cy, rx, ry } => {
                if rx <= 0.0 || ry <= 0.0 {
                    return false;
                }
                let nx = (f64::from(pt.x) - cx) / rx;
                let ny = (f64::from(pt.y) - cy) / ry;
                nx * nx + ny * ny <= 1.0
            }
            ClipExactShape::Path => {
                if pt.x < self.bounds.x
                    || pt.x > self.bounds.right()
                    || pt.y < self.bounds.y
                    || pt.y > self.bounds.bottom()
                {
                    return false;
                }
                let winding = self
                    .path
                    .winding(KurboPoint::new(f64::from(pt.x), f64::from(pt.y)));
                match self.fill_rule {
                    Fill::NonZero => winding != 0,
                    Fill::EvenOdd => (winding & 1) != 0,
                }
            }
        }
    }
}

/// 半开区间矩形点内判定（与 `Scene::hit_test` 一致：`[x, right) × [y, bottom)`）。
#[inline]
pub(crate) fn rect_contains(rect: Rect, pt: Point) -> bool {
    rect.width > 0.0
        && rect.height > 0.0
        && pt.x >= rect.x
        && pt.x < rect.right()
        && pt.y >= rect.y
        && pt.y < rect.bottom()
}

/// 精确四角椭圆圆角与 W3C `corner-shape` / `superellipse(K)` 点内判定（供 `ClipShape::RoundedRect` 与 `inset(... round ...)` 共用）。
///
/// 逐一核验四角（绝不命中首个角盒即早退），保证对角叶形与大凹角重叠盒下命中测试精确无漏判。
pub(crate) fn rounded_rect_contains(rect: Rect, corners: CornerRadii, pt: Point) -> bool {
    if !rect_contains(rect, pt) {
        return false;
    }
    if corners.is_zero() {
        return true;
    }
    let c = corners.clamp_overlap(f64::from(rect.width), f64::from(rect.height));
    let x = f64::from(pt.x);
    let y = f64::from(pt.y);
    let x0 = f64::from(rect.x);
    let y0 = f64::from(rect.y);
    let x1 = f64::from(rect.right());
    let y1 = f64::from(rect.bottom());

    if c.tl.0 > 0.0 && c.tl.1 > 0.0 && x < x0 + c.tl.0 && y < y0 + c.tl.1 {
        let s = (x - x0) / c.tl.0;
        let t = (y - y0) / c.tl.1;
        if !crate::paint::superellipse::point_in_corner_shape(s, t, c.shapes.top_left) {
            return false;
        }
    }
    if c.tr.0 > 0.0 && c.tr.1 > 0.0 && x > x1 - c.tr.0 && y < y0 + c.tr.1 {
        let s = (x1 - x) / c.tr.0;
        let t = (y - y0) / c.tr.1;
        if !crate::paint::superellipse::point_in_corner_shape(s, t, c.shapes.top_right) {
            return false;
        }
    }
    if c.br.0 > 0.0 && c.br.1 > 0.0 && x > x1 - c.br.0 && y > y1 - c.br.1 {
        let s = (x1 - x) / c.br.0;
        let t = (y1 - y) / c.br.1;
        if !crate::paint::superellipse::point_in_corner_shape(s, t, c.shapes.bottom_right) {
            return false;
        }
    }
    if c.bl.0 > 0.0 && c.bl.1 > 0.0 && x < x0 + c.bl.0 && y > y1 - c.bl.1 {
        let s = (x - x0) / c.bl.0;
        let t = (y1 - y) / c.bl.1;
        if !crate::paint::superellipse::point_in_corner_shape(s, t, c.shapes.bottom_left) {
            return false;
        }
    }
    true
}

/// 元素边框盒命中判定：声明了非默认 `corner-shape` 时精确裁除凹/凸角外侧缺口，否则保持轴对齐矩形命中。
pub(crate) fn border_box_hit_contains(
    local_box: Rect,
    resolved: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    local_pt: Point,
) -> bool {
    if !rect_contains(local_box, local_pt) {
        return false;
    }
    if visuals.and_then(|v| v.corner_shapes).is_none() {
        return true;
    }
    let corners = CornerRadii::resolve(resolved, visuals, kurbo_rect(local_box));
    rounded_rect_contains(local_box, corners, local_pt)
}

#[cfg(feature = "effects")]
fn fill_rule_to_peniko(rule: ClipFillRule) -> Fill {
    match rule {
        ClipFillRule::NonZero => Fill::NonZero,
        ClipFillRule::EvenOdd => Fill::EvenOdd,
    }
}

fn kurbo_rect(r: Rect) -> KurboRect {
    KurboRect::new(
        f64::from(r.x),
        f64::from(r.y),
        f64::from(r.right()),
        f64::from(r.bottom()),
    )
}

#[cfg(feature = "effects")]
fn rect_from_kurbo(r: KurboRect) -> Rect {
    let w = (r.x1 - r.x0).max(0.0) as f32;
    let h = (r.y1 - r.y0).max(0.0) as f32;
    let x = r.x0 as f32;
    let y = r.y0 as f32;
    if x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() {
        Rect::new(x, y, w, h)
    } else {
        Rect::new(0.0, 0.0, 0.0, 0.0)
    }
}

/// CSS Backgrounds & Borders 3/4 外扩圆角（用于 `clip-path: margin-box` 无形状形式，与阴影/外轮廓法向系数一致）。
#[cfg(feature = "effects")]
fn outset_corner_radii(base: CornerRadii, margin: [f32; 4]) -> CornerRadii {
    let adjust_corner = |(rx, ry): (f64, f64),
                         mx: f64,
                         my: f64,
                         sh: zenui_style::cascade::CornerShapeVal|
     -> (f64, f64) {
        let f = crate::paint::superellipse::corner_inset_radius_factor(sh);
        let adj = |r: f64, m: f64| -> f64 {
            let em = m * f;
            if r <= 0.0 {
                0.0
            } else if em > 0.0 && r < em {
                let ratio = r / em - 1.0;
                (r + em * (1.0 + ratio * ratio * ratio)).max(0.0)
            } else {
                (r + em).max(0.0)
            }
        };
        let nx = adj(rx, mx);
        let ny = adj(ry, my);
        if nx > 0.0 && ny > 0.0 && nx.is_finite() && ny.is_finite() {
            (nx, ny)
        } else {
            (0.0, 0.0)
        }
    };
    let [mt, mr, mb, ml] = [
        f64::from(margin[0]),
        f64::from(margin[1]),
        f64::from(margin[2]),
        f64::from(margin[3]),
    ];
    CornerRadii {
        tl: adjust_corner(base.tl, ml, mt, base.shapes.top_left),
        tr: adjust_corner(base.tr, mr, mt, base.shapes.top_right),
        br: adjust_corner(base.br, mr, mb, base.shapes.bottom_right),
        bl: adjust_corner(base.bl, ml, mb, base.shapes.bottom_left),
        shapes: base.shapes,
    }
}

#[cfg(feature = "effects")]
fn resolve_reference_box(
    gbox: ClipGeometryBox,
    border_box: Rect,
    border_widths: [f32; 4],
    padding: [f32; 4],
    margin: [f32; 4],
    border_radii: CornerRadii,
) -> (Rect, CornerRadii) {
    match gbox {
        ClipGeometryBox::BorderBox => (border_box, border_radii),
        ClipGeometryBox::PaddingBox => {
            // CSS Overflow 3：滚动条槽位作为内边距区域的视觉延伸，几何参考盒 `padding-box` 保持在内边框边
            // （仅滚动视口内容裁剪扣除 `scrollbar-gutter` 槽位宽度）。
            let x = border_box.x + border_widths[3];
            let y = border_box.y + border_widths[0];
            let w = (border_box.width - border_widths[3] - border_widths[1]).max(0.0);
            let h = (border_box.height - border_widths[0] - border_widths[2]).max(0.0);
            let r = border_radii
                .inset(
                    f64::from(border_widths[0]),
                    f64::from(border_widths[1]),
                    f64::from(border_widths[2]),
                    f64::from(border_widths[3]),
                )
                .clamp_overlap(f64::from(w), f64::from(h));
            (Rect::new(x, y, w, h), r)
        }
        ClipGeometryBox::ContentBox => {
            let top = border_widths[0] + padding[0];
            let right = border_widths[1] + padding[1];
            let bottom = border_widths[2] + padding[2];
            let left = border_widths[3] + padding[3];
            let x = border_box.x + left;
            let y = border_box.y + top;
            let w = (border_box.width - left - right).max(0.0);
            let h = (border_box.height - top - bottom).max(0.0);
            let r = border_radii
                .inset(
                    f64::from(top),
                    f64::from(right),
                    f64::from(bottom),
                    f64::from(left),
                )
                .clamp_overlap(f64::from(w), f64::from(h));
            (Rect::new(x, y, w, h), r)
        }
        ClipGeometryBox::MarginBox => {
            let x = border_box.x - margin[3];
            let y = border_box.y - margin[0];
            let w = (border_box.width + margin[3] + margin[1]).max(0.0);
            let h = (border_box.height + margin[0] + margin[2]).max(0.0);
            let r =
                outset_corner_radii(border_radii, margin).clamp_overlap(f64::from(w), f64::from(h));
            (Rect::new(x, y, w, h), r)
        }
    }
}

#[cfg(feature = "effects")]
fn eval_round_radii(round: Option<ClipRoundRadii>, box_w: f64, box_h: f64) -> CornerRadii {
    let Some(r) = round else {
        return CornerRadii::ZERO;
    };
    let corner = |(lx, ly): (LengthPercentage, LengthPercentage)| -> (f64, f64) {
        let rx = lx.resolve_px_f64(box_w).max(0.0);
        let ry = ly.resolve_px_f64(box_h).max(0.0);
        if rx > 0.0 && ry > 0.0 && rx.is_finite() && ry.is_finite() {
            (rx, ry)
        } else {
            (0.0, 0.0)
        }
    };
    CornerRadii {
        tl: corner(r.top_left),
        tr: corner(r.top_right),
        br: corner(r.bottom_right),
        bl: corner(r.bottom_left),
        shapes: zenui_style::cascade::CornerShapes::ROUND,
    }
    .clamp_overlap(box_w, box_h)
}

#[cfg(feature = "effects")]
fn resolved_rect_or_rrect(rect: Rect, radii: CornerRadii) -> ResolvedClipPath {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || rect.width <= 0.0
        || rect.height <= 0.0
    {
        return ResolvedClipPath::empty(Fill::NonZero);
    }
    let kr = kurbo_rect(rect);
    let clamped = radii.clamp_overlap(kr.width(), kr.height());
    let path = build_rounded_rect_path(kr, clamped);
    let exact = if clamped.is_zero() {
        ClipExactShape::Rect(rect)
    } else {
        ClipExactShape::RoundedRect {
            rect,
            radii: clamped,
        }
    };
    ResolvedClipPath {
        path,
        fill_rule: Fill::NonZero,
        bounds: rect,
        is_empty: false,
        exact,
    }
}

/// 将类型化 [`ClipPathVal`] 按元素本地边框盒与盒模型厚度求值为 [`ResolvedClipPath`]。
#[cfg(feature = "effects")]
pub(crate) fn resolve_clip_path(
    val: &ClipPathVal,
    border_box: Rect,
    border_widths: [f32; 4],
    padding: [f32; 4],
    margin: [f32; 4],
    border_radii: CornerRadii,
) -> ResolvedClipPath {
    let (ref_box, ref_radii) = resolve_reference_box(
        val.reference_box,
        border_box,
        border_widths,
        padding,
        margin,
        border_radii,
    );
    let Some(shape) = &val.shape else {
        // CSS Masking 1：仅声明 `<geometry-box>` 时按参考盒轮廓（含对应圆角）裁剪。
        return resolved_rect_or_rrect(ref_box, ref_radii);
    };

    let ref_x = f64::from(ref_box.x);
    let ref_y = f64::from(ref_box.y);
    let ref_w = f64::from(ref_box.width).max(0.0);
    let ref_h = f64::from(ref_box.height).max(0.0);

    match shape {
        ClipBasicShape::Inset {
            top,
            right,
            bottom,
            left,
            round,
        } => {
            let mut t = top.resolve_px_f64(ref_h);
            let mut r = right.resolve_px_f64(ref_w);
            let mut b = bottom.resolve_px_f64(ref_h);
            let mut l = left.resolve_px_f64(ref_w);
            if !t.is_finite() || !r.is_finite() || !b.is_finite() || !l.is_finite() {
                return ResolvedClipPath::empty(Fill::NonZero);
            }
            // CSS Shapes 1：对向内缩之和超过参考盒尺寸时等比缩放，面积坍缩为 0（如 `inset(50%)`）。
            let h_sum = l + r;
            if h_sum > ref_w && h_sum > 0.0 {
                let s = ref_w / h_sum;
                l *= s;
                r *= s;
            }
            let v_sum = t + b;
            if v_sum > ref_h && v_sum > 0.0 {
                let s = ref_h / v_sum;
                t *= s;
                b *= s;
            }
            let w = (ref_w - l - r).max(0.0);
            let h = (ref_h - t - b).max(0.0);
            let rect = Rect::new((ref_x + l) as f32, (ref_y + t) as f32, w as f32, h as f32);
            let radii = eval_round_radii(*round, w, h);
            resolved_rect_or_rrect(rect, radii)
        }
        ClipBasicShape::Xywh {
            x,
            y,
            width,
            height,
            round,
        } => {
            let lx = x.resolve_px_f64(ref_w);
            let ly = y.resolve_px_f64(ref_h);
            let w = width.resolve_px_f64(ref_w).max(0.0);
            let h = height.resolve_px_f64(ref_h).max(0.0);
            if !lx.is_finite() || !ly.is_finite() || !w.is_finite() || !h.is_finite() {
                return ResolvedClipPath::empty(Fill::NonZero);
            }
            let rect = Rect::new((ref_x + lx) as f32, (ref_y + ly) as f32, w as f32, h as f32);
            let radii = eval_round_radii(*round, w, h);
            resolved_rect_or_rrect(rect, radii)
        }
        ClipBasicShape::Rect {
            top,
            right,
            bottom,
            left,
            round,
        } => {
            let t = match top {
                LengthPercentageOrAuto::Auto => 0.0,
                LengthPercentageOrAuto::Value(lp) => lp.resolve_px_f64(ref_h),
            };
            let l = match left {
                LengthPercentageOrAuto::Auto => 0.0,
                LengthPercentageOrAuto::Value(lp) => lp.resolve_px_f64(ref_w),
            };
            let r_raw = match right {
                LengthPercentageOrAuto::Auto => ref_w,
                LengthPercentageOrAuto::Value(lp) => lp.resolve_px_f64(ref_w),
            };
            let b_raw = match bottom {
                LengthPercentageOrAuto::Auto => ref_h,
                LengthPercentageOrAuto::Value(lp) => lp.resolve_px_f64(ref_h),
            };
            if !t.is_finite() || !l.is_finite() || !r_raw.is_finite() || !b_raw.is_finite() {
                return ResolvedClipPath::empty(Fill::NonZero);
            }
            let r = r_raw.max(l);
            let b = b_raw.max(t);
            let w = (r - l).max(0.0);
            let h = (b - t).max(0.0);
            let rect = Rect::new((ref_x + l) as f32, (ref_y + t) as f32, w as f32, h as f32);
            let radii = eval_round_radii(*round, w, h);
            resolved_rect_or_rrect(rect, radii)
        }
        ClipBasicShape::Circle { radius, center } => {
            let cx = ref_x + center.x.resolve_px_f64(ref_w);
            let cy = ref_y + center.y.resolve_px_f64(ref_h);
            let dx_min = (cx - ref_x).abs().min((ref_x + ref_w - cx).abs());
            let dy_min = (cy - ref_y).abs().min((ref_y + ref_h - cy).abs());
            let dx_max = (cx - ref_x).abs().max((ref_x + ref_w - cx).abs());
            let dy_max = (cy - ref_y).abs().max((ref_y + ref_h - cy).abs());
            let r = match radius {
                ClipShapeRadius::ClosestSide => dx_min.min(dy_min),
                ClipShapeRadius::FarthestSide => dx_max.max(dy_max),
                ClipShapeRadius::Length(lp) => {
                    // CSS Shapes 1：`circle()` 百分比半径相对 `sqrt(w² + h²) / sqrt(2)` 求值。
                    let diag =
                        (ref_w * ref_w + ref_h * ref_h).sqrt() * std::f64::consts::FRAC_1_SQRT_2;
                    lp.resolve_px_f64(diag).max(0.0)
                }
            };
            if !cx.is_finite() || !cy.is_finite() || !r.is_finite() || r <= 0.0 {
                return ResolvedClipPath::empty(Fill::NonZero);
            }
            let path = KurboCircle::new((cx, cy), r).to_path(0.1);
            let bounds = Rect::new(
                (cx - r) as f32,
                (cy - r) as f32,
                (2.0 * r) as f32,
                (2.0 * r) as f32,
            );
            ResolvedClipPath {
                path,
                fill_rule: Fill::NonZero,
                bounds,
                is_empty: false,
                exact: ClipExactShape::Circle { cx, cy, r },
            }
        }
        ClipBasicShape::Ellipse { rx, ry, center } => {
            let cx = ref_x + center.x.resolve_px_f64(ref_w);
            let cy = ref_y + center.y.resolve_px_f64(ref_h);
            let resolve_axis = |spec: ClipShapeRadius, c: f64, origin: f64, len: f64| -> f64 {
                match spec {
                    ClipShapeRadius::ClosestSide => {
                        (c - origin).abs().min((origin + len - c).abs())
                    }
                    ClipShapeRadius::FarthestSide => {
                        (c - origin).abs().max((origin + len - c).abs())
                    }
                    ClipShapeRadius::Length(lp) => lp.resolve_px_f64(len).max(0.0),
                }
            };
            let rx_px = resolve_axis(*rx, cx, ref_x, ref_w);
            let ry_px = resolve_axis(*ry, cy, ref_y, ref_h);
            if !cx.is_finite()
                || !cy.is_finite()
                || !rx_px.is_finite()
                || !ry_px.is_finite()
                || rx_px <= 0.0
                || ry_px <= 0.0
            {
                return ResolvedClipPath::empty(Fill::NonZero);
            }
            let path = KurboEllipse::new((cx, cy), (rx_px, ry_px), 0.0).to_path(0.1);
            let bounds = Rect::new(
                (cx - rx_px) as f32,
                (cy - ry_px) as f32,
                (2.0 * rx_px) as f32,
                (2.0 * ry_px) as f32,
            );
            ResolvedClipPath {
                path,
                fill_rule: Fill::NonZero,
                bounds,
                is_empty: false,
                exact: ClipExactShape::Ellipse {
                    cx,
                    cy,
                    rx: rx_px,
                    ry: ry_px,
                },
            }
        }
        ClipBasicShape::Polygon { fill_rule, points } => {
            let fill = fill_rule_to_peniko(*fill_rule);
            if points.len() < 3 {
                return ResolvedClipPath::empty(fill);
            }
            let mut path = BezPath::new();
            for (idx, (lx, ly)) in points.iter().enumerate() {
                let px = ref_x + lx.resolve_px_f64(ref_w);
                let py = ref_y + ly.resolve_px_f64(ref_h);
                if !px.is_finite() || !py.is_finite() {
                    return ResolvedClipPath::empty(fill);
                }
                if idx == 0 {
                    path.move_to((px, py));
                } else {
                    path.line_to((px, py));
                }
            }
            path.close_path();
            let bounds = rect_from_kurbo(path.bounding_box());
            if bounds.width <= 0.0 || bounds.height <= 0.0 {
                return ResolvedClipPath::empty(fill);
            }
            ResolvedClipPath {
                path,
                fill_rule: fill,
                bounds,
                is_empty: false,
                exact: ClipExactShape::Path,
            }
        }
        ClipBasicShape::Path {
            fill_rule,
            segments,
        } => {
            let fill = fill_rule_to_peniko(*fill_rule);
            if segments.is_empty() {
                return ResolvedClipPath::empty(fill);
            }
            let mut path = BezPath::new();
            let mut cur = KurboPoint::new(ref_x, ref_y);
            let mut sub_start = cur;
            let mut sub_open = false;
            for seg in segments.iter() {
                match *seg {
                    ClipPathSegment::MoveTo { x, y } => {
                        if sub_open {
                            path.close_path();
                        }
                        let pt = KurboPoint::new(ref_x + x.to_f64(), ref_y + y.to_f64());
                        path.move_to(pt);
                        cur = pt;
                        sub_start = pt;
                        sub_open = true;
                    }
                    ClipPathSegment::LineTo { x, y } => {
                        if !sub_open {
                            path.move_to(cur);
                            sub_start = cur;
                            sub_open = true;
                        }
                        let pt = KurboPoint::new(ref_x + x.to_f64(), ref_y + y.to_f64());
                        path.line_to(pt);
                        cur = pt;
                    }
                    ClipPathSegment::QuadTo { cx, cy, x, y } => {
                        if !sub_open {
                            path.move_to(cur);
                            sub_start = cur;
                            sub_open = true;
                        }
                        let cp = KurboPoint::new(ref_x + cx.to_f64(), ref_y + cy.to_f64());
                        let pt = KurboPoint::new(ref_x + x.to_f64(), ref_y + y.to_f64());
                        path.quad_to(cp, pt);
                        cur = pt;
                    }
                    ClipPathSegment::CubicTo {
                        c1x,
                        c1y,
                        c2x,
                        c2y,
                        x,
                        y,
                    } => {
                        if !sub_open {
                            path.move_to(cur);
                            sub_start = cur;
                            sub_open = true;
                        }
                        let c1 = KurboPoint::new(ref_x + c1x.to_f64(), ref_y + c1y.to_f64());
                        let c2 = KurboPoint::new(ref_x + c2x.to_f64(), ref_y + c2y.to_f64());
                        let pt = KurboPoint::new(ref_x + x.to_f64(), ref_y + y.to_f64());
                        path.curve_to(c1, c2, pt);
                        cur = pt;
                    }
                    ClipPathSegment::ArcTo {
                        rx,
                        ry,
                        x_axis_rotation_deg,
                        large_arc,
                        sweep,
                        x,
                        y,
                    } => {
                        let to = KurboPoint::new(ref_x + x.to_f64(), ref_y + y.to_f64());
                        let rx_v = rx.to_f64().abs();
                        let ry_v = ry.to_f64().abs();
                        if (to - cur).hypot2() > 0.0 {
                            if !sub_open {
                                path.move_to(cur);
                                sub_start = cur;
                                sub_open = true;
                            }
                            if rx_v == 0.0 || ry_v == 0.0 {
                                path.line_to(to);
                            } else {
                                let svg_arc = SvgArc {
                                    from: cur,
                                    to,
                                    radii: Vec2::new(rx_v, ry_v),
                                    x_rotation: x_axis_rotation_deg.to_f64().to_radians(),
                                    large_arc,
                                    sweep,
                                };
                                match kurbo_arc_to_path(&svg_arc, &mut path) {
                                    true => {}
                                    false => path.line_to(to),
                                }
                            }
                        }
                        cur = to;
                    }
                    ClipPathSegment::Close => {
                        if sub_open {
                            path.close_path();
                            sub_open = false;
                        }
                        cur = sub_start;
                    }
                }
            }
            // CSS Shapes 1 / SVG 裁剪语义：未显式 `Z` 闭合的子路径隐式闭合，保证 `winding` 命中与填充一致。
            if sub_open {
                path.close_path();
            }
            let bounds = rect_from_kurbo(path.bounding_box());
            if bounds.width <= 0.0 || bounds.height <= 0.0 {
                return ResolvedClipPath::empty(fill);
            }
            ResolvedClipPath {
                path,
                fill_rule: fill,
                bounds,
                is_empty: false,
                exact: ClipExactShape::Path,
            }
        }
    }
}

#[cfg(feature = "effects")]
fn kurbo_arc_to_path(svg_arc: &SvgArc, path: &mut BezPath) -> bool {
    let Some(arc) = vello_common::kurbo::Arc::from_svg_arc(svg_arc) else {
        return false;
    };
    arc.to_cubic_beziers(0.1, |p1, p2, p3| {
        path.curve_to(p1, p2, p3);
    });
    true
}

/// 按元素本地边框盒、布局边厚与圆角解析 `clip-path`（未声明或未启用 `effects` 时返回 `None`）。
#[cfg(feature = "effects")]
pub(super) fn resolve_element_clip_path(
    local_rect: Rect,
    layout: &taffy::Layout,
    resolved: ResolvedStyle,
    paint_visuals: Option<&PaintVisuals>,
) -> Option<Arc<ResolvedClipPath>> {
    let cp_val = paint_visuals.and_then(|v| v.clip_path.as_deref())?;
    let kr = KurboRect::new(
        f64::from(local_rect.x),
        f64::from(local_rect.y),
        f64::from(local_rect.right()),
        f64::from(local_rect.bottom()),
    );
    let border_radii = CornerRadii::resolve(resolved, paint_visuals, kr);
    let border = [
        layout.border.top,
        layout.border.right,
        layout.border.bottom,
        layout.border.left,
    ];
    let padding = [
        layout.padding.top,
        layout.padding.right,
        layout.padding.bottom,
        layout.padding.left,
    ];
    let margin = [
        layout.margin.top,
        layout.margin.right,
        layout.margin.bottom,
        layout.margin.left,
    ];
    Some(Arc::new(resolve_clip_path(
        cp_val,
        local_rect,
        border,
        padding,
        margin,
        border_radii,
    )))
}

#[cfg(not(feature = "effects"))]
pub(super) fn resolve_element_clip_path(
    _local_rect: Rect,
    _layout: &taffy::Layout,
    _resolved: ResolvedStyle,
    _paint_visuals: Option<&PaintVisuals>,
) -> Option<Arc<ResolvedClipPath>> {
    None
}

/// 按元素本地边框盒与 `overflow-x`/`overflow-y` 构造供 `ClipTree` 使用的裁剪形状。
///
/// 双轴均裁剪且内边距盒存在圆角时生成 [`ClipShape::RoundedRect`]（内缩边框厚并做叠角缩减）；
/// 若叠角缩减压小了内边距盒圆角（可能凸出外边框盒），同时返回外边框盒前置裁剪以严格守住 `inner ⊆ outer`；
/// 单轴裁剪沿非裁剪轴展开 `±1e6`（后续在 `ClipTree` 内与祖先视口 AABB 求交，不膨胀包围盒）。
pub(super) fn overflow_clip_shape(
    local_rect: Rect,
    layout: &taffy::Layout,
    resolved: ResolvedStyle,
    paint_visuals: Option<&PaintVisuals>,
) -> Option<(Option<ClipShape>, ClipShape)> {
    let clip_x = resolved.effective_overflow_x().clips();
    let clip_y = resolved.effective_overflow_y().clips();
    if !clip_x && !clip_y {
        return None;
    }
    let (gl, gr) = super::scroll_snap::scrollbar_gutter_insets(resolved, paint_visuals);
    let b_top = layout.border.top;
    let b_right = layout.border.right + gr;
    let b_bottom = layout.border.bottom;
    let b_left = layout.border.left + gl;
    let pad_box = Rect::new(
        local_rect.x + b_left,
        local_rect.y + b_top,
        (local_rect.width - b_left - b_right).max(0.0),
        (local_rect.height - b_top - b_bottom).max(0.0),
    );
    if clip_x && clip_y {
        let kr = KurboRect::new(
            f64::from(local_rect.x),
            f64::from(local_rect.y),
            f64::from(local_rect.right()),
            f64::from(local_rect.bottom()),
        );
        let corners = CornerRadii::resolve(resolved, paint_visuals, kr);
        let (pad_corners, pad_clamped) = corners.inset_clamped(
            f64::from(b_top),
            f64::from(b_right),
            f64::from(b_bottom),
            f64::from(b_left),
            f64::from(pad_box.width),
            f64::from(pad_box.height),
        );
        let outer = (pad_clamped && !corners.is_zero()).then_some(ClipShape::RoundedRect {
            rect: local_rect,
            radii: corners,
        });
        let inner = if pad_corners.is_zero() {
            ClipShape::Rect(pad_box)
        } else {
            ClipShape::RoundedRect {
                rect: pad_box,
                radii: pad_corners,
            }
        };
        Some((outer, inner))
    } else if clip_x {
        Some((
            None,
            ClipShape::Rect(Rect::new(
                pad_box.x,
                pad_box.y - 1e6,
                pad_box.width,
                pad_box.height + 2e6,
            )),
        ))
    } else {
        Some((
            None,
            ClipShape::Rect(Rect::new(
                pad_box.x - 1e6,
                pad_box.y,
                pad_box.width + 2e6,
                pad_box.height,
            )),
        ))
    }
}

fn clip_chain_has_aa_edge(clips: &ClipTree, transforms: &TransformTree, mut id: ClipId) -> bool {
    while id != ClipId::ROOT {
        let node = clips.get(id);
        match node.shape {
            ClipShape::RoundedRect { .. } | ClipShape::ClipPath(_) => return true,
            ClipShape::Rect(_) => {
                if !transforms
                    .get(node.transform_id)
                    .world
                    .is_pure_translation()
                {
                    return true;
                }
            }
        }
        match node.parent {
            Some(p) => id = p,
            None => break,
        }
    }
    false
}

/// 使用显式世界变换矩阵将元素本地保守墨迹范围映射到世界空间，并叠加非轴对齐/曲面裁剪抗锯齿余量与裁剪 AABB 交集。
pub(super) fn compute_world_paint_bounds_with_matrix(
    world_mat: super::motion::PaintMatrix,
    transforms: &TransformTree,
    clips: &ClipTree,
    clip_id: ClipId,
    local_bounds: Rect,
) -> Rect {
    let mapped = world_mat.map_rect(local_bounds);
    let aa = world_mat.world_aa_margin();
    let inflated = if aa > 0.0 && mapped.width > 0.0 && mapped.height > 0.0 {
        Rect::new(
            mapped.x - aa,
            mapped.y - aa,
            mapped.width + 2.0 * aa,
            mapped.height + 2.0 * aa,
        )
    } else {
        mapped
    };
    let clip_node = clips.get(clip_id);
    if clip_node.is_empty {
        return Rect::new(0.0, 0.0, 0.0, 0.0);
    }
    let clip_aabb = clip_node.world_aabb;
    let eff_clip = if clip_chain_has_aa_edge(clips, transforms, clip_id)
        && clip_aabb.width > 0.0
        && clip_aabb.height > 0.0
    {
        let vp = clips.get(ClipId::ROOT).world_aabb;
        intersect_rect(
            Rect::new(
                clip_aabb.x - 1.0,
                clip_aabb.y - 1.0,
                clip_aabb.width + 2.0,
                clip_aabb.height + 2.0,
            ),
            vp,
        )
    } else {
        clip_aabb
    };
    intersect_rect(inflated, eff_clip)
}

/// 将元素本地保守墨迹范围映射到世界空间，并叠加非轴对齐/曲面裁剪抗锯齿余量与裁剪 AABB 交集。
pub(super) fn compute_world_paint_bounds(
    transforms: &TransformTree,
    clips: &ClipTree,
    tid: TransformId,
    local_offset: Point,
    clip_id: ClipId,
    local_bounds: Rect,
) -> Rect {
    let world_mat = transforms.world_with_offset(tid, local_offset);
    compute_world_paint_bounds_with_matrix(world_mat, transforms, clips, clip_id, local_bounds)
}

#[cfg(all(test, feature = "effects"))]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        ClipBasicShape, ClipCoord, ClipFillRule, ClipGeometryBox, ClipPathSegment, ClipPathVal,
        ClipRoundRadii, ClipShapeRadius, FixedPercent, FixedPx, LengthPercentage,
        LengthPercentageOrAuto, ObjectPositionVal,
    };

    use super::*;

    #[test]
    fn inset_50_percent_collapses_empty_for_sr_only() {
        let lp50 = LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0));
        let val = ClipPathVal {
            reference_box: ClipGeometryBox::BorderBox,
            shape: Some(ClipBasicShape::Inset {
                top: lp50,
                right: lp50,
                bottom: lp50,
                left: lp50,
                round: None,
            }),
        };
        let resolved = resolve_clip_path(
            &val,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        );
        assert!(resolved.is_empty);
        assert!(!resolved.contains_local(Point::new(0.5, 0.5)));
    }

    #[test]
    fn inset_round_and_circle_and_ellipse_hit_test_accurately() {
        let p10 = LengthPercentage::Px(FixedPx::from_px_i32(10));
        let r20 = LengthPercentage::Px(FixedPx::from_px_i32(20));
        let inset = resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Inset {
                    top: p10,
                    right: p10,
                    bottom: p10,
                    left: p10,
                    round: Some(ClipRoundRadii {
                        top_left: (r20, r20),
                        top_right: (r20, r20),
                        bottom_right: (r20, r20),
                        bottom_left: (r20, r20),
                    }),
                }),
            },
            Rect::new(0.0, 0.0, 100.0, 100.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        );
        assert!(!inset.is_empty);
        assert!(inset.contains_local(Point::new(50.0, 50.0)));
        // Corner of inset box `(11, 11)` lies outside the 20px rounded corner arc!
        assert!(!inset.contains_local(Point::new(11.0, 11.0)));

        let circle = resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Circle {
                    radius: ClipShapeRadius::ClosestSide,
                    center: ObjectPositionVal {
                        x: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
                        y: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
                    },
                }),
            },
            Rect::new(0.0, 0.0, 100.0, 60.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        );
        // Closest side for 100x60 centered at (50, 30) is r = 30.
        assert!(circle.contains_local(Point::new(50.0, 30.0)));
        assert!(circle.contains_local(Point::new(79.0, 30.0)));
        assert!(!circle.contains_local(Point::new(85.0, 30.0)));
    }

    #[test]
    fn polygon_evenodd_punchout_and_path_arc_and_rect_auto_work() {
        let px = |n: i32| LengthPercentage::Px(FixedPx::from_px_i32(n));
        // EvenOdd nested square frame via SVG `path(evenodd, ...)`: outer 0..100, inner hole 25..75.
        let segs = vec![
            ClipPathSegment::MoveTo {
                x: ClipCoord::from_f64(0.0).unwrap(),
                y: ClipCoord::from_f64(0.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(100.0).unwrap(),
                y: ClipCoord::from_f64(0.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(100.0).unwrap(),
                y: ClipCoord::from_f64(100.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(0.0).unwrap(),
                y: ClipCoord::from_f64(100.0).unwrap(),
            },
            ClipPathSegment::Close,
            ClipPathSegment::MoveTo {
                x: ClipCoord::from_f64(25.0).unwrap(),
                y: ClipCoord::from_f64(25.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(75.0).unwrap(),
                y: ClipCoord::from_f64(25.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(75.0).unwrap(),
                y: ClipCoord::from_f64(75.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(25.0).unwrap(),
                y: ClipCoord::from_f64(75.0).unwrap(),
            },
            ClipPathSegment::Close,
        ];
        let evenodd = resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Path {
                    fill_rule: ClipFillRule::EvenOdd,
                    segments: Arc::from(segs),
                }),
            },
            Rect::new(0.0, 0.0, 100.0, 100.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        );
        assert!(evenodd.contains_local(Point::new(10.0, 10.0)));
        assert!(!evenodd.contains_local(Point::new(50.0, 50.0)));

        // `rect(10px auto auto 20px)` on 100x80 -> x=20..100, y=10..80.
        let rect_shape = resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Rect {
                    top: LengthPercentageOrAuto::Value(px(10)),
                    right: LengthPercentageOrAuto::Auto,
                    bottom: LengthPercentageOrAuto::Auto,
                    left: LengthPercentageOrAuto::Value(px(20)),
                    round: None,
                }),
            },
            Rect::new(0.0, 0.0, 100.0, 80.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        );
        assert_eq!(rect_shape.bounds, Rect::new(20.0, 10.0, 80.0, 70.0));
        assert!(rect_shape.contains_local(Point::new(25.0, 15.0)));
        assert!(!rect_shape.contains_local(Point::new(15.0, 15.0)));
    }

    #[test]
    fn path_drawing_commands_after_close_reopen_and_close_implicit_subpath() {
        let c = |v: f64| ClipCoord::from_f64(v).unwrap();
        // M 0 0 L 10 0 L 10 10 Z L 0 100 L 100 100 -> second subpath is lower-left triangle (0,0)-(0,100)-(100,100).
        let lower_left = resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Path {
                    fill_rule: ClipFillRule::NonZero,
                    segments: Arc::from([
                        ClipPathSegment::MoveTo {
                            x: c(0.0),
                            y: c(0.0),
                        },
                        ClipPathSegment::LineTo {
                            x: c(10.0),
                            y: c(0.0),
                        },
                        ClipPathSegment::LineTo {
                            x: c(10.0),
                            y: c(10.0),
                        },
                        ClipPathSegment::Close,
                        ClipPathSegment::LineTo {
                            x: c(0.0),
                            y: c(100.0),
                        },
                        ClipPathSegment::LineTo {
                            x: c(100.0),
                            y: c(100.0),
                        },
                    ]),
                }),
            },
            Rect::new(0.0, 0.0, 100.0, 100.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        );
        assert!(
            lower_left.contains_local(Point::new(20.0, 50.0)),
            "interior of implicit post-Z subpath must hit"
        );
        assert!(
            !lower_left.contains_local(Point::new(80.0, 50.0)),
            "exterior outside closing edge of implicit post-Z subpath must miss"
        );

        // M 0 0 L 10 0 L 10 10 Z L 100 0 L 100 100 -> upper-right triangle (0,0)-(100,0)-(100,100).
        let upper_right = resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Path {
                    fill_rule: ClipFillRule::NonZero,
                    segments: Arc::from([
                        ClipPathSegment::MoveTo {
                            x: c(0.0),
                            y: c(0.0),
                        },
                        ClipPathSegment::LineTo {
                            x: c(10.0),
                            y: c(0.0),
                        },
                        ClipPathSegment::LineTo {
                            x: c(10.0),
                            y: c(10.0),
                        },
                        ClipPathSegment::Close,
                        ClipPathSegment::LineTo {
                            x: c(100.0),
                            y: c(0.0),
                        },
                        ClipPathSegment::LineTo {
                            x: c(100.0),
                            y: c(100.0),
                        },
                    ]),
                }),
            },
            Rect::new(0.0, 0.0, 100.0, 100.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        );
        assert!(
            upper_right.contains_local(Point::new(80.0, 50.0)),
            "interior of upper-right post-Z triangle must hit"
        );
        assert!(
            !upper_right.contains_local(Point::new(20.0, 50.0)),
            "exterior of upper-right post-Z triangle must miss"
        );
    }
}

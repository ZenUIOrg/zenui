//! 圆角矩形几何原语：支持四角独立与椭圆半径、叠角等比缩减、
//! 内盒半径扣减、阴影扩散半径调整与 `EvenOdd` 复合路径构造。

#[cfg(all(feature = "gpu", feature = "gradients"))]
use vello_common::kurbo::Point as KurboPoint;
use vello_common::kurbo::{BezPath, PathEl, Rect as KurboRect, RoundedRect, Shape};
use zenui_style::BorderStyle;
use zenui_style::cascade::{CornerShapeVal, CornerShapes, LengthPercentage};

use crate::scene::{PaintVisuals, ResolvedStyle, Visual};

use super::superellipse::{
    append_superellipse_corner, clamp_opposite_corner_overlap, corner_inset_radius_factor,
};

/// CSS Backgrounds & Borders 3：单角任一轴半径为 0 时该角为直角，
/// 统一归零避免后续叠角缩减误压缩相邻圆角或生成退化三次贝塞尔曲线。
const fn normalize_corner(rx: f64, ry: f64) -> (f64, f64) {
    if rx > 0.0 && ry > 0.0 && rx.is_finite() && ry.is_finite() {
        (rx, ry)
    } else {
        (0.0, 0.0)
    }
}

/// 四个角的独立椭圆半径 `[(rx, ry)]` 与 W3C `corner-shape`（顺时针：左上、右上、右下、左下）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CornerRadii {
    pub(crate) tl: (f64, f64),
    pub(crate) tr: (f64, f64),
    pub(crate) br: (f64, f64),
    pub(crate) bl: (f64, f64),
    pub(crate) shapes: CornerShapes,
}

impl CornerRadii {
    pub(crate) const ZERO: Self = Self {
        tl: (0.0, 0.0),
        tr: (0.0, 0.0),
        br: (0.0, 0.0),
        bl: (0.0, 0.0),
        shapes: CornerShapes::ROUND,
    };

    /// 构造四角等径圆角（任一轴 `<= 0` 或非有限时按 CSS 规范归零为直角）。
    pub(crate) const fn uniform(rx: f64, ry: f64) -> Self {
        let c = normalize_corner(rx, ry);
        Self {
            tl: c,
            tr: c,
            br: c,
            bl: c,
            shapes: CornerShapes::ROUND,
        }
    }

    /// 附加四角 `corner-shape`（常用于几何单测或非默认超椭圆构造）。
    #[allow(dead_code)]
    pub(crate) const fn with_shapes(mut self, shapes: CornerShapes) -> Self {
        self.shapes = shapes;
        self
    }

    /// 四角形状是否均为默认标准 `round`。
    pub(crate) const fn is_all_round(self) -> bool {
        self.shapes.is_all_round()
    }

    /// 解析最终生效的四角椭圆半径与形状（含邻边缩减与 W3C 对角内凸包防重叠缩放）。
    pub(crate) fn resolve(
        style: ResolvedStyle,
        visuals: Option<&PaintVisuals>,
        rect: KurboRect,
    ) -> Self {
        let w = rect.width().max(0.0);
        let h = rect.height().max(0.0);
        let shapes = visuals
            .and_then(|v| v.corner_shapes)
            .unwrap_or(CornerShapes::ROUND);
        if w <= 0.0 || h <= 0.0 {
            return Self {
                shapes,
                ..Self::ZERO
            };
        }
        if let Some(vis) = visuals
            && let Some(rx_spec) = vis.corner_radii_x
        {
            let eval_r =
                |lp: LengthPercentage, basis: f64| -> f64 { lp.resolve_px_f64(basis).max(0.0) };
            let ry_spec = vis.corner_radii_y;
            let corner = |lx: LengthPercentage, ly: Option<LengthPercentage>| -> (f64, f64) {
                let rx = eval_r(lx, w);
                let ry = match ly {
                    Some(y) => eval_r(y, h),
                    None => match lx {
                        LengthPercentage::Px(_) => rx,
                        other => eval_r(other, h),
                    },
                };
                normalize_corner(rx, ry)
            };
            let raw = Self {
                tl: corner(rx_spec.top_left, ry_spec.map(|y| y.top_left)),
                tr: corner(rx_spec.top_right, ry_spec.map(|y| y.top_right)),
                br: corner(rx_spec.bottom_right, ry_spec.map(|y| y.bottom_right)),
                bl: corner(rx_spec.bottom_left, ry_spec.map(|y| y.bottom_left)),
                shapes,
            };
            return raw.clamp_overlap(w, h);
        }
        let (rx, ry) = style.effective_radii(w as f32, h as f32);
        Self::uniform(f64::from(rx), f64::from(ry))
            .with_shapes(shapes)
            .clamp_overlap(w, h)
    }

    /// 叠角等比缩减：先按 CSS 邻边和 `L_side / sum_radii` 缩减，再按 W3C CSS Borders 4 对角内凸包
    /// 防重叠缩放约束凹角，防止相邻或对角弧段相交。
    pub(crate) fn clamp_overlap(self, width: f64, height: f64) -> Self {
        let tl = normalize_corner(self.tl.0, self.tl.1);
        let tr = normalize_corner(self.tr.0, self.tr.1);
        let br = normalize_corner(self.br.0, self.br.1);
        let bl = normalize_corner(self.bl.0, self.bl.1);
        let mut f = 1.0_f64;
        let top_sum = tl.0 + tr.0;
        if top_sum > 0.0 {
            f = f.min(width / top_sum);
        }
        let bot_sum = bl.0 + br.0;
        if bot_sum > 0.0 {
            f = f.min(width / bot_sum);
        }
        let left_sum = tl.1 + bl.1;
        if left_sum > 0.0 {
            f = f.min(height / left_sum);
        }
        let right_sum = tr.1 + br.1;
        if right_sum > 0.0 {
            f = f.min(height / right_sum);
        }
        let f = f.clamp(0.0, 1.0);
        let adj = Self {
            tl: normalize_corner(tl.0 * f, tl.1 * f),
            tr: normalize_corner(tr.0 * f, tr.1 * f),
            br: normalize_corner(br.0 * f, br.1 * f),
            bl: normalize_corner(bl.0 * f, bl.1 * f),
            shapes: self.shapes,
        };
        clamp_opposite_corner_overlap(adj, width, height)
    }

    /// 按四边厚度 `[top, right, bottom, left]` 扣减内盒圆角半径（遵循 `corner-shape` 法向缩减系数；
    /// `square` 几何上为标准直角恒归零，其余形态任一轴归零则整角直角）。
    pub(crate) fn inset(self, top: f64, right: f64, bottom: f64, left: f64) -> Self {
        let inset_corner = |(rx, ry): (f64, f64), bx: f64, by: f64, sh: CornerShapeVal| {
            if sh.is_square() {
                return (0.0, 0.0);
            }
            let f = corner_inset_radius_factor(sh);
            normalize_corner((rx - bx * f).max(0.0), (ry - by * f).max(0.0))
        };
        Self {
            tl: inset_corner(self.tl, left, top, self.shapes.top_left),
            tr: inset_corner(self.tr, right, top, self.shapes.top_right),
            br: inset_corner(self.br, right, bottom, self.shapes.bottom_right),
            bl: inset_corner(self.bl, left, bottom, self.shapes.bottom_left),
            shapes: self.shapes,
        }
    }

    /// 内缩并执行叠角夹紧，同时返回是否触发了实质叠角半径缩减（忽略 `<= 2e-5 px` 级浮点舍入噪声，
    /// 避免如 `20% 80% 0 0` 的 1-ulp 边界舍入误判 `needs_outer_clip`；真正触发夹紧时返回 `true`，
    /// 调用方须额外施加外盒裁剪或走通用布尔路径以严格守住 `inner ⊆ outer`）。
    pub(crate) fn inset_clamped(
        self,
        top: f64,
        right: f64,
        bottom: f64,
        left: f64,
        inner_width: f64,
        inner_height: f64,
    ) -> (Self, bool) {
        let raw = self.inset(top, right, bottom, left);
        let clamped = raw.clamp_overlap(inner_width, inner_height);
        let max_delta = (raw.tl.0 - clamped.tl.0)
            .abs()
            .max((raw.tl.1 - clamped.tl.1).abs())
            .max((raw.tr.0 - clamped.tr.0).abs())
            .max((raw.tr.1 - clamped.tr.1).abs())
            .max((raw.br.0 - clamped.br.0).abs())
            .max((raw.br.1 - clamped.br.1).abs())
            .max((raw.bl.0 - clamped.bl.0).abs())
            .max((raw.bl.1 - clamped.bl.1).abs());
        let min_pos_w = [top, right, bottom, left]
            .into_iter()
            .filter(|&w| w > 0.0)
            .fold(f64::INFINITY, f64::min);
        let tol = if min_pos_w.is_finite() {
            (2e-5_f64).min(0.01 * min_pos_w)
        } else {
            2e-5_f64
        };
        let was_clamped = max_delta > tol;
        (clamped, was_clamped)
    }

    /// 外轮廓外扩半径（遵循 CSS：直角仅在正偏移/外扩下保持直角，负偏移收缩后任一轴归零则整角直角）。
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn expand(self, delta: f64) -> Self {
        let adj_corner = |(rx, ry): (f64, f64), sh: CornerShapeVal| {
            let f = corner_inset_radius_factor(sh);
            let adj = |r: f64| {
                if r <= 0.0 {
                    0.0
                } else {
                    (r + delta * f).max(0.0)
                }
            };
            normalize_corner(adj(rx), adj(ry))
        };
        Self {
            tl: adj_corner(self.tl, self.shapes.top_left),
            tr: adj_corner(self.tr, self.shapes.top_right),
            br: adj_corner(self.br, self.shapes.bottom_right),
            bl: adj_corner(self.bl, self.shapes.bottom_left),
            shapes: self.shapes,
        }
    }

    /// 阴影扩散半径调整（CSS Backgrounds & Borders 3/4）：直角保持直角；外扩（`spread > 0`）
    /// 且 `0 < r < spread` 时按三次平滑增径，结合 `corner-shape` 法向缩减系数保持边厚一致。
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn adjust_for_shadow(self, spread: f64) -> Self {
        let adj_corner = |(rx, ry): (f64, f64), sh: CornerShapeVal| {
            let f = corner_inset_radius_factor(sh);
            let eff_spread = spread * f;
            let adj = |r: f64| {
                if r <= 0.0 {
                    0.0
                } else if eff_spread > 0.0 && r < eff_spread {
                    let ratio = r / eff_spread - 1.0;
                    (r + eff_spread * (1.0 + ratio * ratio * ratio)).max(0.0)
                } else {
                    (r + eff_spread).max(0.0)
                }
            };
            normalize_corner(adj(rx), adj(ry))
        };
        Self {
            tl: adj_corner(self.tl, self.shapes.top_left),
            tr: adj_corner(self.tr, self.shapes.top_right),
            br: adj_corner(self.br, self.shapes.bottom_right),
            bl: adj_corner(self.bl, self.shapes.bottom_left),
            shapes: self.shapes,
        }
    }

    pub(crate) fn is_zero(self) -> bool {
        self.tl.0 <= 0.0
            && self.tl.1 <= 0.0
            && self.tr.0 <= 0.0
            && self.tr.1 <= 0.0
            && self.br.0 <= 0.0
            && self.br.1 <= 0.0
            && self.bl.0 <= 0.0
            && self.bl.1 <= 0.0
    }

    /// 若四角形状均为标准 `round` 且半径完全一致、均为正圆（`rx == ry`），返回统一半径；否则返回 `None`。
    #[cfg_attr(not(any(feature = "gpu", feature = "effects")), allow(dead_code))]
    pub(crate) fn uniform_circular(self) -> Option<f64> {
        if !self.shapes.is_all_round() {
            return None;
        }
        let r = self.tl.0;
        let same = (self.tl.1 - r).abs() <= 1e-3
            && (self.tr.0 - r).abs() <= 1e-3
            && (self.tr.1 - r).abs() <= 1e-3
            && (self.br.0 - r).abs() <= 1e-3
            && (self.br.1 - r).abs() <= 1e-3
            && (self.bl.0 - r).abs() <= 1e-3
            && (self.bl.1 - r).abs() <= 1e-3;
        same.then_some(r)
    }
}

/// 解析四边有效边框宽度 `[top, right, bottom, left]`（ADR-0075 无隐式控件边框，默认 0px）。
pub(crate) fn effective_border_widths(
    _visual: Visual,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
) -> [f32; 4] {
    if style.border_style() == BorderStyle::None && visuals.and_then(|v| v.border_styles).is_none()
    {
        return [0.0; 4];
    }
    let mut widths = style.border_widths().map(|w| w.unwrap_or(0.0).max(0.0));
    if let Some(styles) = visuals.and_then(|v| v.border_styles) {
        for i in 0..4 {
            if styles[i].suppresses_border_width() {
                widths[i] = 0.0;
            }
        }
    }
    widths
}

/// 构造四角独立椭圆圆角与 W3C `corner-shape` / `superellipse(K)` 路径。
///
/// 四角等径正圆且全为 `round` 时沿用 `kurbo::RoundedRect::to_path(0.1)`，与既有渲染基线像素级对齐；
/// 其余情形按四角独立椭圆半径与形状分别生成精确 `BezPath`（含 `bevel`/`squircle`/`square`/`scoop`/`notch`/一般超椭圆）。
#[cfg_attr(not(any(feature = "gpu", feature = "effects")), allow(dead_code))]
pub(crate) fn build_rounded_rect_path(rect: KurboRect, corners: CornerRadii) -> BezPath {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return BezPath::new();
    }
    let c = corners.clamp_overlap(rect.width(), rect.height());
    if c.is_zero() || c.shapes.to_array().iter().all(|s| s.is_square()) {
        return rect.to_path(0.1);
    }
    if let Some(r) = c.uniform_circular() {
        return RoundedRect::from_rect(rect, r).to_path(0.1);
    }
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let mut path = BezPath::new();

    path.move_to((x0 + c.tl.0, y0));
    path.line_to((x1 - c.tr.0, y0));
    if c.tr.0 > 0.0 && c.tr.1 > 0.0 {
        append_superellipse_corner(
            &mut path,
            1,
            x0,
            y0,
            x1,
            y1,
            c.tr.0,
            c.tr.1,
            c.shapes.top_right,
        );
    }
    path.line_to((x1, y1 - c.br.1));
    if c.br.0 > 0.0 && c.br.1 > 0.0 {
        append_superellipse_corner(
            &mut path,
            2,
            x0,
            y0,
            x1,
            y1,
            c.br.0,
            c.br.1,
            c.shapes.bottom_right,
        );
    }
    path.line_to((x0 + c.bl.0, y1));
    if c.bl.0 > 0.0 && c.bl.1 > 0.0 {
        append_superellipse_corner(
            &mut path,
            3,
            x0,
            y0,
            x1,
            y1,
            c.bl.0,
            c.bl.1,
            c.shapes.bottom_left,
        );
    }
    path.line_to((x0, y0 + c.tl.1));
    if c.tl.0 > 0.0 && c.tl.1 > 0.0 {
        append_superellipse_corner(
            &mut path,
            0,
            x0,
            y0,
            x1,
            y1,
            c.tl.0,
            c.tl.1,
            c.shapes.top_left,
        );
    }
    path.close_path();
    path
}

/// 将 `src` 的全部路径元素追加到 `dst`，用于构造 `Fill::EvenOdd` 环形或挖空路径。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) fn append_path(dst: &mut BezPath, src: &BezPath) {
    for el in src.elements() {
        match *el {
            PathEl::MoveTo(p) => dst.move_to(p),
            PathEl::LineTo(p) => dst.line_to(p),
            PathEl::QuadTo(p1, p2) => dst.quad_to(p1, p2),
            PathEl::CurveTo(p1, p2, p3) => dst.curve_to(p1, p2, p3),
            PathEl::ClosePath => dst.close_path(),
        }
    }
}

/// 按 `[top, right, bottom, left]` 向内收缩矩形（保证宽/高不小于 0）。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) fn inset_rect(
    rect: KurboRect,
    top: f64,
    right: f64,
    bottom: f64,
    left: f64,
) -> KurboRect {
    let x0 = rect.x0 + left;
    let y0 = rect.y0 + top;
    let x1 = (rect.x1 - right).max(x0);
    let y1 = (rect.y1 - bottom).max(y0);
    KurboRect::new(x0, y0, x1, y1)
}

/// 用过 `(cx, cy)`、法向 `(nx, ny)` 的半平面裁剪凸多边形（`keep_pos = true` 保留点积 `>= 0` 一侧）。
#[cfg(all(feature = "gpu", feature = "gradients"))]
pub(super) fn clip_poly_by_halfplane(
    poly: &[(f64, f64)],
    cx: f64,
    cy: f64,
    nx: f64,
    ny: f64,
    keep_pos: bool,
) -> Vec<(f64, f64)> {
    if poly.is_empty() {
        return Vec::new();
    }
    let sign = if keep_pos { 1.0 } else { -1.0 };
    let eval = |p: (f64, f64)| sign * ((p.0 - cx) * nx + (p.1 - cy) * ny);
    let mut out = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let da = eval(a);
        let db = eval(b);
        let in_a = da >= 0.0;
        let in_b = db >= 0.0;
        if in_a {
            out.push(a);
        }
        if in_a != in_b && da != 0.0 && db != 0.0 {
            let denom = da - db;
            if denom.abs() > 0.0 {
                let t = (da / denom).clamp(0.0, 1.0);
                out.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
        }
    }
    out
}

#[cfg(all(feature = "gpu", feature = "gradients"))]
pub(super) fn poly_area_and_centroid(poly: &[(f64, f64)]) -> (f64, KurboPoint) {
    if poly.len() < 3 {
        return (0.0, KurboPoint::ZERO);
    }
    let mut area2 = 0.0_f64;
    let (mut sx, mut sy) = (0.0_f64, 0.0_f64);
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        area2 += a.0 * b.1 - b.0 * a.1;
        sx += a.0;
        sy += a.1;
    }
    let n = poly.len() as f64;
    (0.5 * area2.abs(), KurboPoint::new(sx / n, sy / n))
}

#[cfg(all(feature = "gpu", feature = "gradients"))]
pub(super) fn poly_to_bezpath(poly: &[(f64, f64)]) -> BezPath {
    let mut path = BezPath::new();
    if let Some(&first) = poly.first() {
        path.move_to(first);
        for &pt in &poly[1..] {
            path.line_to(pt);
        }
        path.close_path();
    }
    path
}

#[cfg(all(feature = "gpu", feature = "gradients"))]
pub(super) fn poly_bbox(poly: &[(f64, f64)]) -> KurboRect {
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for &(px, py) in poly {
        x0 = x0.min(px);
        y0 = y0.min(py);
        x1 = x1.max(px);
        y1 = y1.max(py);
    }
    if x0 <= x1 && y0 <= y1 {
        KurboRect::new(x0, y0, x1, y1)
    } else {
        KurboRect::ZERO
    }
}

#[cfg(all(feature = "gpu", feature = "gradients"))]
pub(super) fn rect_corners(r: KurboRect) -> [(f64, f64); 4] {
    [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_style::cascade::{BorderRadii, FixedPx};

    #[test]
    fn adjust_for_shadow_matches_css_backgrounds_3_cubic_expansion_and_linear_contraction() {
        let zero = CornerRadii::ZERO.adjust_for_shadow(20.0);
        assert_eq!(zero.tl, (0.0, 0.0));

        // 0 < r < spread (outer expansion): r + d * (1 + (r/d - 1)^3)
        let small = CornerRadii::uniform(1.0, 2.0).adjust_for_shadow(20.0);
        let expected_1 = 1.0 + 20.0 * (1.0 + (1.0_f64 / 20.0 - 1.0).powi(3));
        let expected_2 = 2.0 + 20.0 * (1.0 + (2.0_f64 / 20.0 - 1.0).powi(3));
        assert!((small.tl.0 - expected_1).abs() < 1e-9, "got {}", small.tl.0);
        assert!((small.tl.1 - expected_2).abs() < 1e-9, "got {}", small.tl.1);

        // r >= spread: r + spread
        let large = CornerRadii::uniform(25.0, 25.0).adjust_for_shadow(20.0);
        assert!((large.tl.0 - 45.0).abs() < 1e-9);

        // spread < 0 (contraction): positive axes shrink linearly; zeroed axis normalizes entire corner to sharp.
        let shrunk = CornerRadii::uniform(10.0, 6.0).adjust_for_shadow(-4.0);
        assert!((shrunk.tl.0 - 6.0).abs() < 1e-9);
        assert!((shrunk.tl.1 - 2.0).abs() < 1e-9);

        let zeroed_shadow = CornerRadii::uniform(10.0, 2.0).adjust_for_shadow(-4.0);
        assert!(zeroed_shadow.is_zero());

        let zeroed_inset = CornerRadii {
            tl: (190.0, 50.0),
            tr: (20.0, 4.0),
            br: (0.0, 0.0),
            bl: (0.0, 0.0),
            shapes: CornerShapes::ROUND,
        }
        .inset(4.0, 2.0, 0.0, 0.0)
        .clamp_overlap(200.0, 100.0);
        assert_eq!(zeroed_inset.tr, (0.0, 0.0));
        assert!((zeroed_inset.tl.0 - 190.0).abs() < 1e-6);

        let zeroed_expand = CornerRadii::uniform(10.0, 2.0).expand(-3.0);
        assert!(zeroed_expand.is_zero());
    }

    #[test]
    fn resolve_partial_pill_and_zero_axis_corner_follow_css_overlap_scaling() {
        let rect = KurboRect::new(0.0, 0.0, 200.0, 100.0);
        let px = |v: f64| LengthPercentage::Px(FixedPx::from_f64_px(v));
        let vis_top_full = PaintVisuals {
            corner_radii_x: Some(BorderRadii {
                top_left: px(9999.0),
                top_right: px(9999.0),
                bottom_right: px(0.0),
                bottom_left: px(0.0),
            }),
            ..PaintVisuals::default()
        };
        let top_full = CornerRadii::resolve(ResolvedStyle::initial(), Some(&vis_top_full), rect);
        assert!((top_full.tl.0 - 100.0).abs() < 1e-6);
        assert!((top_full.tl.1 - 100.0).abs() < 1e-6);
        assert!((top_full.tr.0 - 100.0).abs() < 1e-6);
        assert_eq!(top_full.br, (0.0, 0.0));
        assert_eq!(top_full.bl, (0.0, 0.0));

        // Single corner with `ry == 0` is sharp and must not shrink adjacent rounded corner.
        let vis_zero_axis = PaintVisuals {
            corner_radii_x: Some(BorderRadii {
                top_left: px(190.0),
                top_right: px(20.0),
                bottom_right: px(0.0),
                bottom_left: px(0.0),
            }),
            corner_radii_y: Some(BorderRadii {
                top_left: px(50.0),
                top_right: px(0.0),
                bottom_right: px(0.0),
                bottom_left: px(0.0),
            }),
            ..PaintVisuals::default()
        };
        let zero_axis = CornerRadii::resolve(ResolvedStyle::initial(), Some(&vis_zero_axis), rect);
        assert!((zero_axis.tl.0 - 190.0).abs() < 1e-6);
        assert!((zero_axis.tl.1 - 50.0).abs() < 1e-6);
        assert_eq!(zero_axis.tr, (0.0, 0.0));

        // Uniform zero-axis corner (`rx > 0, ry == 0`) normalizes to sharp zero in every entry point
        // and produces an exact sharp rectangle path (never a beveled parallelogram).
        assert!(CornerRadii::uniform(30.0, 0.0).is_zero());
        let raw_unnorm = CornerRadii {
            tl: (30.0, 0.0),
            tr: (30.0, 0.0),
            br: (30.0, 0.0),
            bl: (30.0, 0.0),
            shapes: CornerShapes::ROUND,
        };
        let thin_rect = KurboRect::new(0.0, 0.0, 200.0, 20.0);
        let path = build_rounded_rect_path(thin_rect, raw_unnorm);
        assert_eq!(path.bounding_box(), thin_rect);
        assert!(
            !path
                .elements()
                .iter()
                .any(|el| matches!(el, PathEl::CurveTo(..))),
            "zero-axis uniform corner must produce straight rect path, got {path:?}"
        );
        // Verify `path` visits exact sharp corners (0,0) and (200,0), not beveled (30,0)/(170,0).
        let has_origin_corner = path.elements().iter().any(|el| {
            matches!(el, PathEl::MoveTo(p) | PathEl::LineTo(p) if p.x.abs() < 1e-6 && p.y.abs() < 1e-6)
        });
        assert!(
            has_origin_corner,
            "sharp rect path must visit (0,0), got {path:?}"
        );
    }
}

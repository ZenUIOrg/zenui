//! 圆角矩形几何原语：支持四角独立与椭圆半径、叠角等比缩减、
//! 内盒半径扣减、阴影扩散半径调整与 `EvenOdd` 复合路径构造。

use vello_common::kurbo::{
    BezPath, PathEl, Point as KurboPoint, Rect as KurboRect, RoundedRect, Shape,
};
use zenui_style::cascade::LengthPercentage;

use crate::scene::{PaintVisuals, ResolvedStyle};

/// CSS Backgrounds & Borders 3：单角任一轴半径为 0 时该角为直角，
/// 统一归零避免后续叠角缩减误压缩相邻圆角或生成退化三次贝塞尔曲线。
const fn normalize_corner(rx: f64, ry: f64) -> (f64, f64) {
    if rx > 0.0 && ry > 0.0 && rx.is_finite() && ry.is_finite() {
        (rx, ry)
    } else {
        (0.0, 0.0)
    }
}

/// 四个角的独立椭圆半径 `[(rx, ry)]`（顺时针：左上、右上、右下、左下）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CornerRadii {
    pub(crate) tl: (f64, f64),
    pub(crate) tr: (f64, f64),
    pub(crate) br: (f64, f64),
    pub(crate) bl: (f64, f64),
}

impl CornerRadii {
    pub(crate) const ZERO: Self = Self {
        tl: (0.0, 0.0),
        tr: (0.0, 0.0),
        br: (0.0, 0.0),
        bl: (0.0, 0.0),
    };

    /// 构造四角等径圆角（任一轴 `<= 0` 或非有限时按 CSS 规范归零为直角）。
    pub(crate) const fn uniform(rx: f64, ry: f64) -> Self {
        let c = normalize_corner(rx, ry);
        Self {
            tl: c,
            tr: c,
            br: c,
            bl: c,
        }
    }

    /// 解析最终生效的四角椭圆半径（含叠角超界等比缩减）。
    pub(crate) fn resolve(
        style: ResolvedStyle,
        visuals: Option<&PaintVisuals>,
        rect: KurboRect,
    ) -> Self {
        let w = rect.width().max(0.0);
        let h = rect.height().max(0.0);
        if w <= 0.0 || h <= 0.0 {
            return Self::ZERO;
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
            };
            return raw.clamp_overlap(w, h);
        }
        let (rx, ry) = style.effective_radii(w as f32, h as f32);
        Self::uniform(f64::from(rx), f64::from(ry))
    }

    /// 叠角等比缩减：按 `f = min(1, L_side / sum_radii)` 统一缩减四角超界半径，防止相邻弧段相交。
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
        Self {
            tl: normalize_corner(tl.0 * f, tl.1 * f),
            tr: normalize_corner(tr.0 * f, tr.1 * f),
            br: normalize_corner(br.0 * f, br.1 * f),
            bl: normalize_corner(bl.0 * f, bl.1 * f),
        }
    }

    /// 按四边厚度 `[top, right, bottom, left]` 扣减内盒圆角半径（`max(0, r - edge)`，任一轴归零则整角直角）。
    pub(crate) fn inset(self, top: f64, right: f64, bottom: f64, left: f64) -> Self {
        Self {
            tl: normalize_corner((self.tl.0 - left).max(0.0), (self.tl.1 - top).max(0.0)),
            tr: normalize_corner((self.tr.0 - right).max(0.0), (self.tr.1 - top).max(0.0)),
            br: normalize_corner((self.br.0 - right).max(0.0), (self.br.1 - bottom).max(0.0)),
            bl: normalize_corner((self.bl.0 - left).max(0.0), (self.bl.1 - bottom).max(0.0)),
        }
    }

    /// 外轮廓外扩半径（遵循 CSS：直角仅在正偏移/外扩下保持直角，负偏移收缩后任一轴归零则整角直角）。
    pub(crate) fn expand(self, delta: f64) -> Self {
        let adj = |r: f64| {
            if r <= 0.0 { 0.0 } else { (r + delta).max(0.0) }
        };
        Self {
            tl: normalize_corner(adj(self.tl.0), adj(self.tl.1)),
            tr: normalize_corner(adj(self.tr.0), adj(self.tr.1)),
            br: normalize_corner(adj(self.br.0), adj(self.br.1)),
            bl: normalize_corner(adj(self.bl.0), adj(self.bl.1)),
        }
    }

    /// 阴影扩散半径调整（CSS Backgrounds & Borders 3）：直角保持直角；外扩（`spread > 0`）
    /// 且 `0 < r < spread` 时按 `r + spread * (1 + (r/spread - 1)^3)` 连续平滑增径，其余直接 `max(0, r + spread)`，
    /// 收缩后任一轴归零则整角归一为直角。
    pub(crate) fn adjust_for_shadow(self, spread: f64) -> Self {
        let adj = |r: f64| {
            if r <= 0.0 {
                0.0
            } else if spread > 0.0 && r < spread {
                let ratio = r / spread - 1.0;
                (r + spread * (1.0 + ratio * ratio * ratio)).max(0.0)
            } else {
                (r + spread).max(0.0)
            }
        };
        Self {
            tl: normalize_corner(adj(self.tl.0), adj(self.tl.1)),
            tr: normalize_corner(adj(self.tr.0), adj(self.tr.1)),
            br: normalize_corner(adj(self.br.0), adj(self.br.1)),
            bl: normalize_corner(adj(self.bl.0), adj(self.bl.1)),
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

    /// 若四角半径完全一致且均为正圆（`rx == ry`），返回统一半径；否则返回 `None`。
    pub(crate) fn uniform_circular(self) -> Option<f64> {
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

/// 构造四角独立椭圆圆角矩形路径。
///
/// 四角等径正圆时沿用 `kurbo::RoundedRect::to_path(0.1)`，与既有渲染基线像素级对齐；
/// 非等径或逐角不同半径时用四段三次贝塞尔四分之一椭圆精确编码。
pub(crate) fn build_rounded_rect_path(rect: KurboRect, corners: CornerRadii) -> BezPath {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return BezPath::new();
    }
    let c = corners.clamp_overlap(rect.width(), rect.height());
    if c.is_zero() {
        return rect.to_path(0.1);
    }
    if let Some(r) = c.uniform_circular() {
        return RoundedRect::from_rect(rect, r).to_path(0.1);
    }
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let mut path = BezPath::new();

    path.move_to((x0 + c.tl.0, y0));
    path.line_to((x1 - c.tr.0, y0));
    if c.tr.0 > 0.0 && c.tr.1 > 0.0 {
        path.curve_to(
            (x1 - c.tr.0 + c.tr.0 * KAPPA, y0),
            (x1, y0 + c.tr.1 - c.tr.1 * KAPPA),
            (x1, y0 + c.tr.1),
        );
    }
    path.line_to((x1, y1 - c.br.1));
    if c.br.0 > 0.0 && c.br.1 > 0.0 {
        path.curve_to(
            (x1, y1 - c.br.1 + c.br.1 * KAPPA),
            (x1 - c.br.0 + c.br.0 * KAPPA, y1),
            (x1 - c.br.0, y1),
        );
    }
    path.line_to((x0 + c.bl.0, y1));
    if c.bl.0 > 0.0 && c.bl.1 > 0.0 {
        path.curve_to(
            (x0 + c.bl.0 - c.bl.0 * KAPPA, y1),
            (x0, y1 - c.bl.1 + c.bl.1 * KAPPA),
            (x0, y1 - c.bl.1),
        );
    }
    path.line_to((x0, y0 + c.tl.1));
    if c.tl.0 > 0.0 && c.tl.1 > 0.0 {
        path.curve_to(
            (x0, y0 + c.tl.1 - c.tl.1 * KAPPA),
            (x0 + c.tl.0 - c.tl.0 * KAPPA, y0),
            (x0 + c.tl.0, y0),
        );
    }
    path.close_path();
    path
}

/// 将 `src` 的全部路径元素追加到 `dst`，用于构造 `Fill::EvenOdd` 环形或挖空路径。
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

//! 圆角矩形几何原语：支持四角独立与椭圆半径、CSS Backgrounds 3 §5.5 叠角缩减、
//! 内盒半径扣减、阴影扩散半径调整与 `EvenOdd` 复合路径构造。

use vello_gpu::kurbo::{BezPath, PathEl, Rect as KurboRect, RoundedRect, Shape};
use zenui_style::cascade::LengthPercentage;

use crate::scene::{PaintVisuals, ResolvedStyle};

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

    /// 构造四角等径圆角。
    pub(crate) const fn uniform(rx: f64, ry: f64) -> Self {
        Self {
            tl: (rx, ry),
            tr: (rx, ry),
            br: (rx, ry),
            bl: (rx, ry),
        }
    }

    /// 解析最终生效的四角椭圆半径（含 CSS Backgrounds 3 §5.5 叠角等比缩减）。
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
            let eval_r = |lp: LengthPercentage, basis: f64| -> f64 {
                match lp {
                    LengthPercentage::Px(px) => {
                        let v = f64::from(px.to_f32_px()).max(0.0);
                        if v >= 9999.0 { w.min(h) * 0.5 } else { v }
                    }
                    other => f64::from(other.resolve_px(basis as f32)).max(0.0),
                }
            };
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
                (rx, ry)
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

    /// CSS Backgrounds 3 §5.5：按 `f = min(1, L_side / sum_radii)` 等比缩减四角超界半径。
    pub(crate) fn clamp_overlap(self, width: f64, height: f64) -> Self {
        let mut f = 1.0_f64;
        let top_sum = self.tl.0 + self.tr.0;
        if top_sum > 0.0 {
            f = f.min(width / top_sum);
        }
        let bot_sum = self.bl.0 + self.br.0;
        if bot_sum > 0.0 {
            f = f.min(width / bot_sum);
        }
        let left_sum = self.tl.1 + self.bl.1;
        if left_sum > 0.0 {
            f = f.min(height / left_sum);
        }
        let right_sum = self.tr.1 + self.br.1;
        if right_sum > 0.0 {
            f = f.min(height / right_sum);
        }
        let f = f.clamp(0.0, 1.0);
        Self {
            tl: (self.tl.0 * f, self.tl.1 * f),
            tr: (self.tr.0 * f, self.tr.1 * f),
            br: (self.br.0 * f, self.br.1 * f),
            bl: (self.bl.0 * f, self.bl.1 * f),
        }
    }

    /// 按四边厚度 `[top, right, bottom, left]` 扣减内盒圆角半径（`max(0, r - edge)`）。
    pub(crate) fn inset(self, top: f64, right: f64, bottom: f64, left: f64) -> Self {
        Self {
            tl: ((self.tl.0 - left).max(0.0), (self.tl.1 - top).max(0.0)),
            tr: ((self.tr.0 - right).max(0.0), (self.tr.1 - top).max(0.0)),
            br: ((self.br.0 - right).max(0.0), (self.br.1 - bottom).max(0.0)),
            bl: ((self.bl.0 - left).max(0.0), (self.bl.1 - bottom).max(0.0)),
        }
    }

    /// 外轮廓外扩半径（遵循 CSS：直角仅在正偏移/外扩下按等距外扩，避免切角）。
    pub(crate) fn expand(self, delta: f64) -> Self {
        let adj = |r: f64| {
            if r <= 0.0 { 0.0 } else { (r + delta).max(0.0) }
        };
        Self {
            tl: (adj(self.tl.0), adj(self.tl.1)),
            tr: (adj(self.tr.0), adj(self.tr.1)),
            br: (adj(self.br.0), adj(self.br.1)),
            bl: (adj(self.bl.0), adj(self.bl.1)),
        }
    }

    /// CSS Backgrounds 3 §7.1.1 阴影扩散半径调整（直角保持直角，收缩平滑过渡）。
    pub(crate) fn adjust_for_shadow(self, spread: f64) -> Self {
        let adj = |r: f64| {
            if r <= 0.0 {
                0.0
            } else if spread >= 0.0 || r >= -spread {
                (r + spread).max(0.0)
            } else {
                let ratio = r / (-spread) - 1.0;
                (r + spread * (1.0 + ratio * ratio * ratio)).max(0.0)
            }
        };
        Self {
            tl: (adj(self.tl.0), adj(self.tl.1)),
            tr: (adj(self.tr.0), adj(self.tr.1)),
            br: (adj(self.br.0), adj(self.br.1)),
            bl: (adj(self.bl.0), adj(self.bl.1)),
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
    if corners.is_zero() {
        return rect.to_path(0.1);
    }
    let c = corners.clamp_overlap(rect.width(), rect.height());
    if let Some(r) = c.uniform_circular() {
        return RoundedRect::from_rect(rect, r).to_path(0.1);
    }
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let mut path = BezPath::new();

    path.move_to((x0 + c.tl.0, y0));
    path.line_to((x1 - c.tr.0, y0));
    if c.tr.0 > 0.0 || c.tr.1 > 0.0 {
        path.curve_to(
            (x1 - c.tr.0 + c.tr.0 * KAPPA, y0),
            (x1, y0 + c.tr.1 - c.tr.1 * KAPPA),
            (x1, y0 + c.tr.1),
        );
    }
    path.line_to((x1, y1 - c.br.1));
    if c.br.0 > 0.0 || c.br.1 > 0.0 {
        path.curve_to(
            (x1, y1 - c.br.1 + c.br.1 * KAPPA),
            (x1 - c.br.0 + c.br.0 * KAPPA, y1),
            (x1 - c.br.0, y1),
        );
    }
    path.line_to((x0 + c.bl.0, y1));
    if c.bl.0 > 0.0 || c.bl.1 > 0.0 {
        path.curve_to(
            (x0 + c.bl.0 - c.bl.0 * KAPPA, y1),
            (x0, y1 - c.bl.1 + c.bl.1 * KAPPA),
            (x0, y1 - c.bl.1),
        );
    }
    path.line_to((x0, y0 + c.tl.1));
    if c.tl.0 > 0.0 || c.tl.1 > 0.0 {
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

//! 逻辑坐标到物理像素的精确 2×2 微分几何缩放度量。
//!
//! 供渐变、边框与文本装饰线统一按物理像素执行 Nyquist 分辨极限与条纹垂直间距判断：
//! 对任意可逆 2×2 线性矩阵 $M$ 与标量场 $t(p)$，相邻周期的精确物理垂直间距为
//! $\lambda_{\text{phys}}(p) = \text{span} \cdot |\det M| / \|M(J \nabla t(p))\|$，
//! 对旋转、各向异性缩放与极端斜切变换均严格成立。

use vello_common::kurbo::Affine;
#[cfg(feature = "gradients")]
use vello_common::kurbo::Rect as KurboRect;

/// 亚像素单轴投影与重复周期 Nyquist 阈值（物理像素）。
pub(super) const SUBPIXEL_REPEAT_THRESHOLD: f64 = 0.5;

/// 逻辑坐标到物理像素的 2×2 线性缩放度量（来自 `item_transform = window_scale * item.transform`）。
#[derive(Clone, Copy, Debug)]
pub(super) struct PaintScale {
    lin: [f64; 4],
}

impl PaintScale {
    #[cfg(test)]
    pub(super) const IDENTITY: Self = Self {
        lin: [1.0, 0.0, 0.0, 1.0],
    };

    #[cfg(all(test, any(feature = "dashed-borders", feature = "gradients")))]
    pub(super) const fn uniform(s: f64) -> Self {
        Self {
            lin: [s, 0.0, 0.0, s],
        }
    }

    pub(super) fn from_affine(xf: Affine) -> Self {
        let [a, b, c, d, _, _] = xf.as_coeffs();
        Self { lin: [a, b, c, d] }
    }

    #[cfg(feature = "gradients")]
    pub(super) fn vec_len(self, vx: f64, vy: f64) -> f64 {
        let [a, b, c, d] = self.lin;
        (a * vx + c * vy).hypot(b * vx + d * vy)
    }

    /// 逻辑 `+X` 切向单位向量映射后的物理像素长度 `||M(1, 0)||`（用于 1D 沿边虚线/装饰线）。
    pub(super) fn axis_x(self) -> f64 {
        self.lin[0].hypot(self.lin[1])
    }

    /// 逻辑 `+Y` 切向单位向量映射后的物理像素长度 `||M(0, 1)||`（用于 1D 沿边虚线）。
    pub(super) fn axis_y(self) -> f64 {
        self.lin[2].hypot(self.lin[3])
    }

    /// 逻辑 `X` 方向等值线（切向 `(0, 1)`）在物理像素下的精确垂直间距缩放 `|det M| / ||M(0, 1)||`。
    ///
    /// 正交缩放/旋转下等价于 `axis_x()`；斜切下给出真实瓦片列/垂直条纹的 Nyquist 垂直间距。
    pub(super) fn perp_scale_x(self) -> f64 {
        let [a, b, c, d] = self.lin;
        let det = (a * d - b * c).abs();
        let ay = self.axis_y();
        if det > 0.0 && ay > 0.0 && det.is_finite() && ay.is_finite() {
            det / ay
        } else {
            0.0
        }
    }

    /// 逻辑 `Y` 方向等值线（切向 `(1, 0)`）在物理像素下的精确垂直间距缩放 `|det M| / ||M(1, 0)||`。
    ///
    /// 正交缩放/旋转下等价于 `axis_y()`；斜切下给出真实瓦片行/水平条纹的 Nyquist 垂直间距。
    pub(super) fn perp_scale_y(self) -> f64 {
        let [a, b, c, d] = self.lin;
        let det = (a * d - b * c).abs();
        let ax = self.axis_x();
        if det > 0.0 && ax > 0.0 && det.is_finite() && ax.is_finite() {
            det / ax
        } else {
            0.0
        }
    }

    /// 2×2 线性变换可逆且两垂直轴像素缩放均严格为正（奇异/零缩放/非有限变换返回 `false`）。
    pub(super) fn is_invertible(self) -> bool {
        let [a, b, c, d] = self.lin;
        let det = (a * d - b * c).abs();
        a.is_finite()
            && b.is_finite()
            && c.is_finite()
            && d.is_finite()
            && det.is_finite()
            && det > 0.0
            && self.perp_scale_x() > 0.0
            && self.perp_scale_y() > 0.0
    }

    /// 2×2 线性矩阵精确最大奇异值 `σ_max`（对旋转、缩放与斜切均精确）。
    pub(super) fn max_scale(self) -> f64 {
        let [a, b, c, d] = self.lin;
        let p = a * a + b * b + c * c + d * d;
        let q = (a * d - b * c).abs();
        0.5 * ((p + 2.0 * q).max(0.0).sqrt() + (p - 2.0 * q).max(0.0).sqrt())
    }

    /// 2×2 线性矩阵精确最小奇异值 `σ_min`（对旋转、缩放与斜切均精确）。
    #[cfg(feature = "gradients")]
    pub(super) fn min_scale(self) -> f64 {
        let [a, b, c, d] = self.lin;
        let p = a * a + b * b + c * c + d * d;
        let q = (a * d - b * c).abs();
        0.5 * ((p + 2.0 * q).max(0.0).sqrt() - (p - 2.0 * q).max(0.0).sqrt()).max(0.0)
    }

    /// 逻辑单位法向 `(dx, dy)`、逻辑周期 `period_log` 的条纹在物理像素下的精确垂直间距。
    #[cfg(feature = "gradients")]
    pub(super) fn linear_period_phys(self, dx: f64, dy: f64, period_log: f64) -> f64 {
        let [a, b, c, d] = self.lin;
        let det = (a * d - b * c).abs();
        if !det.is_finite() || det == 0.0 {
            return 0.0;
        }
        let tangent_len = self.vec_len(-dy, dx);
        if tangent_len > 0.0 && tangent_len.is_finite() {
            let perp = det / tangent_len;
            if perp.is_finite() {
                return period_log * perp;
            }
        }
        period_log * self.vec_len(dx, dy)
    }

    /// 椭圆半轴 `(rx, ry)` 在物理像素下的最大半轴长 `σ_max(M · diag(rx, ry))`。
    #[cfg(feature = "gradients")]
    pub(super) fn ellipse_max_radius_phys(self, rx: f64, ry: f64) -> f64 {
        let [a, b, c, d] = self.lin;
        Self {
            lin: [a * rx, b * rx, c * ry, d * ry],
        }
        .max_scale()
    }

    /// 椭圆半轴 `(rx, ry)` 在物理像素下的最小半轴长 `σ_min(M · diag(rx, ry))`。
    #[cfg(feature = "gradients")]
    pub(super) fn ellipse_min_radius_phys(self, rx: f64, ry: f64) -> f64 {
        let [a, b, c, d] = self.lin;
        Self {
            lin: [a * rx, b * rx, c * ry, d * ry],
        }
        .min_scale()
    }

    /// 计算重复椭圆径向渐变在矩形 `rect` 上精确的最大局部物理垂直周期 `max_{p in rect} λ_phys(p)`。
    ///
    /// 因 `λ_phys(u, v) = dr * |det M| / ||M J ∇R||` 对射线方向 `(u, v)` 零次齐次，
    /// 其全局最大值必在 `rect` 四角或二次型 `H` 最小特征向量射线与 `rect` 的交集处取得（无相消公式）。
    #[cfg(feature = "gradients")]
    pub(super) fn radial_max_period_phys(
        self,
        rect: KurboRect,
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
        dr: f64,
    ) -> f64 {
        let [a, b, c, d] = self.lin;
        let det = (a * d - b * c).abs();
        if !det.is_finite()
            || det <= 0.0
            || !rx.is_finite()
            || !ry.is_finite()
            || rx <= 0.0
            || ry <= 0.0
            || !dr.is_finite()
            || dr <= 0.0
        {
            return 0.0;
        }
        let (eux, euy) = (c / rx, d / rx);
        let (evx, evy) = (-a / ry, -b / ry);
        let s = eux.abs().max(euy.abs()).max(evx.abs()).max(evy.abs());
        if !s.is_finite() || s <= 0.0 {
            return 0.0;
        }
        let (nux, nuy, nvx, nvy) = (eux / s, euy / s, evx / s, evy / s);
        let qa = nux * nux + nuy * nuy;
        let qb = nux * nvx + nuy * nvy;
        let qc = nvx * nvx + nvy * nvy;
        let eval_uv = |u: f64, v: f64| -> f64 {
            let r = u.hypot(v);
            if !r.is_finite() || r <= 0.0 {
                return 0.0;
            }
            let (nu, nv) = (u / r, v / r);
            let q = (qa * nu * nu + 2.0 * qb * nu * nv + qc * nv * nv).max(0.0);
            if q > 0.0 && q.is_finite() {
                dr * (det / s) / q.sqrt()
            } else {
                0.0
            }
        };
        let u_a = (rect.x0 - cx) / rx;
        let u_b = (rect.x1 - cx) / rx;
        let v_a = (rect.y0 - cy) / ry;
        let v_b = (rect.y1 - cy) / ry;
        let (u0, u1) = (u_a.min(u_b), u_a.max(u_b));
        let (v0, v1) = (v_a.min(v_b), v_a.max(v_b));
        let mut best = eval_uv(u0, v0)
            .max(eval_uv(u1, v0))
            .max(eval_uv(u0, v1))
            .max(eval_uv(u1, v1));

        // 最小特征值对应特征向量（无相消形式：`A >= C` 用 `(-B, mu_max - C)`，否则用 `(mu_max - A, -B)`）。
        let mu_max = 0.5 * (qa + qc + (qa - qc).hypot(2.0 * qb));
        let (wu, wv) = if qa >= qc {
            (-qb, mu_max - qc)
        } else {
            (mu_max - qa, -qb)
        };
        let wn = wu.hypot(wv);
        if wn.is_finite() && wn > 0.0 {
            let (du, dv) = (wu / wn, wv / wn);
            let slab = |lo: f64, hi: f64, w: f64| -> Option<(f64, f64)> {
                if w.abs() <= 1e-15 {
                    (lo <= 0.0 && hi >= 0.0).then_some((f64::NEG_INFINITY, f64::INFINITY))
                } else {
                    let (t0, t1) = (lo / w, hi / w);
                    Some((t0.min(t1), t0.max(t1)))
                }
            };
            if let (Some((tu0, tu1)), Some((tv0, tv1))) = (slab(u0, u1, du), slab(v0, v1, dv))
                && tu0.max(tv0) <= tu1.min(tv1)
            {
                best = best.max(dr * self.ellipse_max_radius_phys(rx, ry));
            }
        }
        best
    }

    /// 圆锥中心 `(cx, cy)` 在 `tile` 上的精确最大物理等效半径
    /// `max_{p in tile} |det M| · ||p - c||^2 / ||M(p - c)||`。
    ///
    /// 乘以 `2π · span` 即为任意各向异性缩放/斜切下 `tile` 内圆锥条纹的最大精确物理垂直间距；
    /// 因函数沿径向严格递增，最大值必在矩形四条边上取得，且每条边上至多存在一个内部极大值点（唯一三次方程下穿根）。
    #[cfg(feature = "gradients")]
    pub(super) fn conic_max_radius_phys(self, tile: KurboRect, cx: f64, cy: f64) -> f64 {
        let [a, b, c, d] = self.lin;
        let det = (a * d - b * c).abs();
        if !det.is_finite() || det <= 0.0 {
            return 0.0;
        }
        let eval_f = |vx: f64, vy: f64| -> f64 {
            let r = vx.hypot(vy);
            let mv = self.vec_len(vx, vy);
            if r > 0.0 && mv > 0.0 && r.is_finite() && mv.is_finite() {
                det * r * (r / mv)
            } else {
                0.0
            }
        };
        let edges = [
            ((tile.x0, tile.y0), (tile.x1, tile.y0)),
            ((tile.x1, tile.y0), (tile.x1, tile.y1)),
            ((tile.x1, tile.y1), (tile.x0, tile.y1)),
            ((tile.x0, tile.y1), (tile.x0, tile.y0)),
        ];
        let mut best = 0.0_f64;
        for (p0, p1) in edges {
            let v0x = p0.0 - cx;
            let v0y = p0.1 - cy;
            let dvx = p1.0 - p0.0;
            let dvy = p1.1 - p0.1;
            best = best.max(eval_f(v0x, v0y));
            best = best.max(eval_f(p1.0 - cx, p1.1 - cy));

            // 归一化向量消除极大/极小尺度下的四次方溢出或下溢。
            let sv = v0x.abs().max(v0y.abs()).max(dvx.abs()).max(dvy.abs());
            if !sv.is_finite() || sv <= 0.0 {
                continue;
            }
            let (nv0x, nv0y, ndvx, ndvy) = (v0x / sv, v0y / sv, dvx / sv, dvy / sv);
            let u0x = a * nv0x + c * nv0y;
            let u0y = b * nv0x + d * nv0y;
            let dux = a * ndvx + c * ndvy;
            let duy = b * ndvx + d * ndvy;
            let su = u0x.abs().max(u0y.abs()).max(dux.abs()).max(duy.abs());
            if !su.is_finite() || su <= 0.0 {
                continue;
            }
            let (nu0x, nu0y, ndux, nduy) = (u0x / su, u0y / su, dux / su, duy / su);

            let a1 = ndvx * ndvx + ndvy * ndvy;
            let b1 = 2.0 * (nv0x * ndvx + nv0y * ndvy);
            let c1 = nv0x * nv0x + nv0y * nv0y;
            let a2 = ndux * ndux + nduy * nduy;
            let b2 = 2.0 * (nu0x * ndux + nu0y * nduy);
            let c2 = nu0x * nu0x + nu0y * nu0y;
            if a1 <= 0.0 || a2 <= 0.0 {
                continue;
            }
            let k3 = 2.0 * a1 * a2;
            let k2 = 3.0 * a1 * b2;
            let k1 = 4.0 * a1 * c2 + b1 * b2 - 2.0 * c1 * a2;
            let k0 = 2.0 * b1 * c2 - c1 * b2;

            // `P'(s) = 3 k3 s^2 + 2 k2 s + k1`；仅在两实根 `[r1, r2]` 之间 `P` 严格单调递减，
            // 故 `f(s)` 最多存在一个内部极大值点，且必为 `P` 在 `[lo, hi]` 内的唯一零点。
            let qa = 3.0 * k3;
            let qb = 2.0 * k2;
            let disc = qb * qb - 4.0 * qa * k1;
            if !disc.is_finite() || disc <= 0.0 {
                continue;
            }
            let sqrt_d = disc.sqrt();
            let r1 = (-qb - sqrt_d) / (2.0 * qa);
            let r2 = (-qb + sqrt_d) / (2.0 * qa);
            let lo = r1.min(r2).max(0.0);
            let hi = r1.max(r2).min(1.0);
            if !lo.is_finite() || !hi.is_finite() || lo >= hi {
                continue;
            }
            let eval_p = |s: f64| ((k3 * s + k2) * s + k1) * s + k0;
            if eval_p(lo) > 0.0 && eval_p(hi) < 0.0 {
                let mut l = lo;
                let mut r = hi;
                for _ in 0..40 {
                    let m = 0.5 * (l + r);
                    if eval_p(m) > 0.0 {
                        l = m;
                    } else {
                        r = m;
                    }
                }
                let s_opt = 0.5 * (l + r);
                best = best.max(eval_f(v0x + s_opt * dvx, v0y + s_opt * dvy));
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "gradients")]
    #[test]
    fn conic_max_radius_phys_handles_anisotropy_and_skew_exactly() {
        // `scale(100, 1)` 上 `0.2×20` 居中圆锥的精确最大等效半径为 1000.0。
        let tile = KurboRect::new(0.0, 0.0, 0.2, 20.0);
        let scale = PaintScale::from_affine(Affine::scale_non_uniform(100.0, 1.0));
        let r_max = scale.conic_max_radius_phys(tile, 0.1, 10.0);
        assert!(
            (r_max - 1000.0).abs() < 1e-6,
            "anisotropic scale(100, 1) conic max radius should be 1000.0, got {r_max}"
        );

        // 居中极端斜切 `skewX(1000)`：左右边中点取极值 `500.0`。
        let unit = KurboRect::new(0.0, 0.0, 1.0, 1.0);
        let skew = PaintScale::from_affine(Affine::new([1.0, 0.0, 1000.0, 1.0, 0.0, 0.0]));
        let r_skew_center = skew.conic_max_radius_phys(unit, 0.5, 0.5);
        assert!(
            (r_skew_center - 500.0).abs() < 1e-3,
            "centered skewX(1000) conic max radius should be ~500.0, got {r_skew_center}"
        );

        // 远偏心 `skewX(1000)` 在 `[10, 11] × [0, 1]`、圆心 `(0, 0)`：无虚假 1000× 虚高，精确为 `11.0`。
        let off = KurboRect::new(10.0, 0.0, 11.0, 1.0);
        let r_skew_off = skew.conic_max_radius_phys(off, 0.0, 0.0);
        assert!(
            (r_skew_off - 11.0).abs() < 1e-6,
            "off-center skewX(1000) conic max radius should be 11.0, got {r_skew_off}"
        );

        // 退化奇异矩阵返回 0.0。
        let singular = PaintScale::from_affine(Affine::scale_non_uniform(10.0, 0.0));
        assert_eq!(singular.conic_max_radius_phys(tile, 0.1, 10.0), 0.0);
    }

    #[test]
    fn perp_scale_matches_orthogonal_and_tracks_skew_normal_spacing() {
        let ortho = PaintScale::from_affine(Affine::scale_non_uniform(3.0, 5.0));
        assert!((ortho.perp_scale_x() - 3.0).abs() < 1e-12);
        assert!((ortho.perp_scale_y() - 5.0).abs() < 1e-12);

        // `skewX(89deg)`：`axis_y ≈ 57.3`，但垂直于 `X` 轴网格线的真实间距仅为 `1 / 57.3 ≈ 0.01745`。
        let k = 89.0_f64.to_radians().tan();
        let skewed = PaintScale::from_affine(Affine::new([1.0, 0.0, k, 1.0, 0.0, 0.0]));
        assert!(
            (skewed.perp_scale_x() - 1.0 / (1.0 + k * k).sqrt()).abs() < 1e-12,
            "skewed perp_scale_x = {}",
            skewed.perp_scale_x()
        );
        assert!((skewed.perp_scale_y() - 1.0).abs() < 1e-12);

        // Extreme anisotropic + skew matrix uses exact `det / tangent_len`.
        #[cfg(feature = "gradients")]
        {
            let aniso_skew =
                PaintScale::from_affine(Affine::new([1e-13, 0.0, 1000.0, 1.0, 0.0, 0.0]));
            let period_y = aniso_skew.linear_period_phys(0.0, 1.0, 1.0);
            assert!(
                (period_y - 1.0).abs() < 1e-9,
                "linear_period_phys under [1e-13, 0, 1000, 1] along Y must be 1.0, got {period_y}"
            );
        }
    }

    #[cfg(feature = "gradients")]
    #[test]
    fn radial_max_period_phys_exact_extremes() {
        // 1. Corner-dominated elliptical wing: center period is 0.45px, top wing corner is ~4.8px.
        let rect = KurboRect::new(0.0, 0.0, 400.0, 20_000.0);
        let max_wing =
            PaintScale::IDENTITY.radial_max_period_phys(rect, 200.0, -0.5, 3.0, 0.225, 2.0);
        let (u0, v0) = (-200.0_f64 / 3.0, 0.5_f64 / 0.225);
        let expected = 2.0 * u0.hypot(v0) / (u0 / 3.0).hypot(v0 / 0.225);
        assert!(
            (max_wing - expected).abs() < 1e-9 && max_wing > 4.0,
            "wing corner max period must match exact analytical {expected}, got {max_wing}"
        );

        // 2. Interior major-axis crossing (`v = 0` inside rect): achieves full `dr * rx = 100.0`.
        let crossing = KurboRect::new(50.0, -20.0, 150.0, 20.0);
        let max_cross =
            PaintScale::IDENTITY.radial_max_period_phys(crossing, 0.0, 0.0, 50.0, 0.2, 2.0);
        assert!(
            (max_cross - 100.0).abs() < 1e-9,
            "interior major-axis ray crossing must reach exact dr * rx = 100.0, got {max_cross}"
        );

        // 3. Skewed rotated ellipse: matches 4-edge dense boundary scan within 1e-4 (degree-0 homogeneous).
        let skew_rot = PaintScale::from_affine(
            Affine::rotate(0.47) * Affine::new([1.5, 0.0, 2.3, 0.8, 0.0, 0.0]),
        );
        let box_r = KurboRect::new(10.0, -30.0, 110.0, 50.0);
        let exact = skew_rot.radial_max_period_phys(box_r, -20.0, 5.0, 30.0, 2.0, 1.5);
        let mut edge_max = 0.0_f64;
        let edges = [
            ((box_r.x0, box_r.y0), (box_r.x1, box_r.y0)),
            ((box_r.x1, box_r.y0), (box_r.x1, box_r.y1)),
            ((box_r.x1, box_r.y1), (box_r.x0, box_r.y1)),
            ((box_r.x0, box_r.y1), (box_r.x0, box_r.y0)),
        ];
        for ((x0, y0), (x1, y1)) in edges {
            for k in 0..=20_000 {
                let t = k as f64 / 20_000.0;
                let x = x0 + (x1 - x0) * t;
                let y = y0 + (y1 - y0) * t;
                let (uu, vv) = ((x + 20.0) / 30.0, (y - 5.0) / 2.0);
                let r = uu.hypot(vv);
                let gx = (uu / r) / 30.0;
                let gy = (vv / r) / 2.0;
                let g_len = gx.hypot(gy);
                let p = skew_rot.linear_period_phys(gx / g_len, gy / g_len, 1.5 / g_len);
                edge_max = edge_max.max(p);
            }
        }
        assert!(
            exact >= edge_max - 1e-9 && (exact - edge_max) / exact < 1e-4,
            "skewed rotated radial_max_period_phys exact={exact} vs edge_max={edge_max}"
        );
    }
}

//! S06 复杂结构属性插值器：阴影列表、2D 变换（含矩阵 QR 分解）、滤镜链、`clip-path`、网格轨道与自定义属性。

use std::sync::Arc;

use super::animate::{
    interpolate_color_oklab, interpolate_fixed_deg, interpolate_fixed_factor, interpolate_fixed_px,
    interpolate_length_percentage, interpolate_lp_or_auto,
};
use super::clip_path_ir::{ClipBasicShape, ClipPathVal, ClipRoundRadii, ClipShapeRadius};
use super::computed::{
    BackgroundSizeLayer, BoxShadowLayer, CustomPropValue, GridTrackBreadth, GridTrackEntry,
    GridTrackSize, MaskLayers, ObjectPositionVal, TextShadowLayer, Transform2dOp,
};
use super::filter_ir::FilterOp;
use super::types::{ColorRgba, FixedDeg, FixedFactor, FixedPx, LengthPercentage};

/// 连续插值 `box-shadow` 列表（不足侧以透明零偏移同 `inset` 阴影补齐；
/// 同位置 `inset` 不一致时返回 `None`，由调用方决定离散翻转或跳过过渡）。
pub(crate) fn interpolate_box_shadows_cont(
    from: Option<&[BoxShadowLayer]>,
    to: Option<&[BoxShadowLayer]>,
    t: f64,
) -> Option<Option<Arc<[BoxShadowLayer]>>> {
    let a = from.unwrap_or(&[]);
    let b = to.unwrap_or(&[]);
    if a.is_empty() && b.is_empty() {
        return Some(None);
    }
    let len = a.len().max(b.len());
    // 任一同下标层 `inset` 不匹配则无法连续插值。
    for i in 0..a.len().min(b.len()) {
        if a[i].inset != b[i].inset {
            return None;
        }
    }
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let sa = a.get(i).copied().unwrap_or_else(|| BoxShadowLayer {
            inset: b[i].inset,
            offset_x: FixedPx::ZERO,
            offset_y: FixedPx::ZERO,
            blur_radius: FixedPx::ZERO,
            spread_radius: FixedPx::ZERO,
            color: ColorRgba::TRANSPARENT,
        });
        let sb = b.get(i).copied().unwrap_or_else(|| BoxShadowLayer {
            inset: a[i].inset,
            offset_x: FixedPx::ZERO,
            offset_y: FixedPx::ZERO,
            blur_radius: FixedPx::ZERO,
            spread_radius: FixedPx::ZERO,
            color: ColorRgba::TRANSPARENT,
        });
        out.push(BoxShadowLayer {
            inset: sa.inset,
            offset_x: interpolate_fixed_px(sa.offset_x, sb.offset_x, t, false),
            offset_y: interpolate_fixed_px(sa.offset_y, sb.offset_y, t, false),
            blur_radius: interpolate_fixed_px(sa.blur_radius, sb.blur_radius, t, true),
            spread_radius: interpolate_fixed_px(sa.spread_radius, sb.spread_radius, t, false),
            color: interpolate_color_oklab(sa.color, sb.color, t),
        });
    }
    Some(Some(Arc::from(out)))
}

/// 插值 `text-shadow` 列表（不足侧以透明零偏移阴影补齐，颜色经 Oklab 插值）。
pub(crate) fn interpolate_text_shadows(
    from: Option<&[TextShadowLayer]>,
    to: Option<&[TextShadowLayer]>,
    t: f64,
) -> Option<Arc<[TextShadowLayer]>> {
    let a = from.unwrap_or(&[]);
    let b = to.unwrap_or(&[]);
    if a.is_empty() && b.is_empty() {
        return None;
    }
    let len = a.len().max(b.len());
    let zero = TextShadowLayer {
        offset_x: FixedPx::ZERO,
        offset_y: FixedPx::ZERO,
        blur_radius: FixedPx::ZERO,
        color: ColorRgba::TRANSPARENT,
    };
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let sa = a.get(i).copied().unwrap_or(zero);
        let sb = b.get(i).copied().unwrap_or(zero);
        out.push(TextShadowLayer {
            offset_x: interpolate_fixed_px(sa.offset_x, sb.offset_x, t, false),
            offset_y: interpolate_fixed_px(sa.offset_y, sb.offset_y, t, false),
            blur_radius: interpolate_fixed_px(sa.blur_radius, sb.blur_radius, t, true),
            color: interpolate_color_oklab(sa.color, sb.color, t),
        });
    }
    Some(Arc::from(out))
}

/// 构造单个 [`Transform2dOp`] 的恒等对应操作（用于一侧为 `none` 或短列表补齐）。
fn identity_transform_op(op: Transform2dOp) -> Transform2dOp {
    match op {
        Transform2dOp::Translate(_, _) => Transform2dOp::Translate(
            LengthPercentage::Px(FixedPx::ZERO),
            LengthPercentage::Px(FixedPx::ZERO),
        ),
        Transform2dOp::Scale(_, _) => Transform2dOp::Scale(FixedFactor::ONE, FixedFactor::ONE),
        Transform2dOp::Rotate(_) => Transform2dOp::Rotate(FixedDeg::ZERO),
        Transform2dOp::Skew(_, _) => Transform2dOp::Skew(FixedDeg::ZERO, FixedDeg::ZERO),
        Transform2dOp::Matrix { .. } => Transform2dOp::Matrix {
            a: FixedFactor::ONE,
            b: FixedFactor::ZERO,
            c: FixedFactor::ZERO,
            d: FixedFactor::ONE,
            e: FixedPx::ZERO,
            f: FixedPx::ZERO,
        },
    }
}

fn transform_op_same_kind(a: Transform2dOp, b: Transform2dOp) -> bool {
    matches!(
        (a, b),
        (
            Transform2dOp::Translate(_, _),
            Transform2dOp::Translate(_, _)
        ) | (Transform2dOp::Scale(_, _), Transform2dOp::Scale(_, _))
            | (Transform2dOp::Rotate(_), Transform2dOp::Rotate(_))
            | (Transform2dOp::Skew(_, _), Transform2dOp::Skew(_, _))
    )
}

fn interpolate_transform_op_pair(
    a: Transform2dOp,
    b: Transform2dOp,
    t: f64,
) -> Option<Transform2dOp> {
    match (a, b) {
        (Transform2dOp::Translate(ax, ay), Transform2dOp::Translate(bx, by)) => {
            Some(Transform2dOp::Translate(
                interpolate_length_percentage(ax, bx, t, false)?,
                interpolate_length_percentage(ay, by, t, false)?,
            ))
        }
        (Transform2dOp::Scale(ax, ay), Transform2dOp::Scale(bx, by)) => Some(Transform2dOp::Scale(
            interpolate_fixed_factor(ax, bx, t),
            interpolate_fixed_factor(ay, by, t),
        )),
        (Transform2dOp::Rotate(ad), Transform2dOp::Rotate(bd)) => {
            Some(Transform2dOp::Rotate(interpolate_fixed_deg(ad, bd, t)))
        }
        (Transform2dOp::Skew(ax, ay), Transform2dOp::Skew(bx, by)) => Some(Transform2dOp::Skew(
            interpolate_fixed_deg(ax, bx, t),
            interpolate_fixed_deg(ay, by, t),
        )),
        _ => None,
    }
}

/// 2D 仿射矩阵 `[a, b, c, d, e, f]`（列主序：`x' = ax + cy + e`, `y' = bx + dy + f`）。
#[derive(Clone, Copy)]
struct Mat2d([f64; 6]);

impl Mat2d {
    const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn mul(self, rhs: Self) -> Self {
        let [a1, b1, c1, d1, e1, f1] = self.0;
        let [a2, b2, c2, d2, e2, f2] = rhs.0;
        Self([
            a1 * a2 + c1 * b2,
            b1 * a2 + d1 * b2,
            a1 * c2 + c1 * d2,
            b1 * c2 + d1 * d2,
            a1 * e2 + c1 * f2 + e1,
            b1 * e2 + d1 * f2 + f1,
        ])
    }

    fn from_ops_px_only(ops: &[Transform2dOp]) -> Option<Self> {
        let mut m = Self::IDENTITY;
        for &op in ops {
            let step = match op {
                Transform2dOp::Translate(x, y) => {
                    let LengthPercentage::Px(px) = x else {
                        return None;
                    };
                    let LengthPercentage::Px(py) = y else {
                        return None;
                    };
                    Self([1.0, 0.0, 0.0, 1.0, px.to_f64_px(), py.to_f64_px()])
                }
                Transform2dOp::Scale(sx, sy) => {
                    Self([sx.to_f64(), 0.0, 0.0, sy.to_f64(), 0.0, 0.0])
                }
                Transform2dOp::Rotate(deg) => {
                    let rad = deg.to_f64_deg().to_radians();
                    let (s, c) = rad.sin_cos();
                    Self([c, s, -s, c, 0.0, 0.0])
                }
                Transform2dOp::Skew(ax, ay) => Self([
                    1.0,
                    ay.to_f64_deg().to_radians().tan(),
                    ax.to_f64_deg().to_radians().tan(),
                    1.0,
                    0.0,
                    0.0,
                ]),
                Transform2dOp::Matrix { a, b, c, d, e, f } => Self([
                    a.to_f64(),
                    b.to_f64(),
                    c.to_f64(),
                    d.to_f64(),
                    e.to_f64_px(),
                    f.to_f64_px(),
                ]),
            };
            m = m.mul(step);
        }
        Some(m)
    }
}

/// 按 CSS Transforms Level 1 2D 矩阵分解算法插值两个可逆 2D 矩阵（奇异矩阵返回 `None` 交离散兜底）。
fn interpolate_mat2d_qr(m1: Mat2d, m2: Mat2d, t: f64) -> Option<Transform2dOp> {
    struct Decomp {
        tx: f64,
        ty: f64,
        sx: f64,
        sy: f64,
        angle: f64,
        m11: f64,
        m12: f64,
        m21: f64,
        m22: f64,
    }
    fn decompose(m: Mat2d) -> Option<Decomp> {
        let [mut r00, mut r01, mut r10, mut r11, tx, ty] = m.0;
        let det = r00 * r11 - r01 * r10;
        if !det.is_finite() || det.abs() < 1e-9 {
            return None;
        }
        let mut sx = (r00 * r00 + r01 * r01).sqrt();
        if sx < 1e-9 {
            return None;
        }
        r00 /= sx;
        r01 /= sx;
        let mut sy = (r10 * r10 + r11 * r11).sqrt();
        if sy < 1e-9 {
            return None;
        }
        r10 /= sy;
        r11 /= sy;
        if r00 * r11 - r01 * r10 < 0.0 {
            if r00 < r11 {
                sx = -sx;
                r00 = -r00;
                r01 = -r01;
            } else {
                sy = -sy;
                r10 = -r10;
                r11 = -r11;
            }
        }
        let angle = r01.atan2(r00);
        let (s, c) = (-angle).sin_cos();
        let m11 = r00 * c - r01 * s;
        let m12 = r00 * s + r01 * c;
        let m21 = r10 * c - r11 * s;
        let m22 = r10 * s + r11 * c;
        Some(Decomp {
            tx,
            ty,
            sx,
            sy,
            angle,
            m11,
            m12,
            m21,
            m22,
        })
    }
    let mut d1 = decompose(m1)?;
    let mut d2 = decompose(m2)?;
    if (d1.sx < 0.0 && d2.sy < 0.0) || (d1.sy < 0.0 && d2.sx < 0.0) {
        d1.sx = -d1.sx;
        d1.sy = -d1.sy;
        d1.angle += if d1.angle < 0.0 {
            std::f64::consts::PI
        } else {
            -std::f64::consts::PI
        };
    }
    // 选择最短旋转弧度差。
    let mut diff = d2.angle - d1.angle;
    while diff > std::f64::consts::PI {
        diff -= 2.0 * std::f64::consts::PI;
    }
    while diff < -std::f64::consts::PI {
        diff += 2.0 * std::f64::consts::PI;
    }
    d2.angle = d1.angle + diff;

    let lerp = |a: f64, b: f64| a + (b - a) * t;
    let tx = lerp(d1.tx, d2.tx);
    let ty = lerp(d1.ty, d2.ty);
    let sx = lerp(d1.sx, d2.sx);
    let sy = lerp(d1.sy, d2.sy);
    let angle = lerp(d1.angle, d2.angle);
    let m11 = lerp(d1.m11, d2.m11);
    let m12 = lerp(d1.m12, d2.m12);
    let m21 = lerp(d1.m21, d2.m21);
    let m22 = lerp(d1.m22, d2.m22);

    // 重新组合：Translate(tx, ty) * Rotate(angle) * Residual * Scale(sx, sy)。
    let (s, c) = angle.sin_cos();
    let rot = Mat2d([c, s, -s, c, tx, ty]);
    let res = Mat2d([m11, m12, m21, m22, 0.0, 0.0]);
    let sc = Mat2d([sx, 0.0, 0.0, sy, 0.0, 0.0]);
    let [a, b, c2, d, e, f] = rot.mul(res).mul(sc).0;
    Some(Transform2dOp::Matrix {
        a: FixedFactor::from_f64(a),
        b: FixedFactor::from_f64(b),
        c: FixedFactor::from_f64(c2),
        d: FixedFactor::from_f64(d),
        e: FixedPx::from_f64_px(e),
        f: FixedPx::from_f64_px(f),
    })
}

/// 插值 2D `transform` 操作列表：优先同构算子逐项插值，否则回退 CSS Transforms 1 QR 2D 分解；
/// 奇异不可逆矩阵或含百分比的不兼容操作列按 CSS Transforms 1 规范在当前运行过渡内回退 50% 离散跳变，
/// 保持 `transform` 的非离散动画类别而不放弃过渡。
pub(crate) fn interpolate_transform_ops_cont(
    from: Option<&[Transform2dOp]>,
    to: Option<&[Transform2dOp]>,
    t: f64,
) -> Option<Option<Arc<[Transform2dOp]>>> {
    let a = from.unwrap_or(&[]);
    let b = to.unwrap_or(&[]);
    if a.is_empty() && b.is_empty() {
        return Some(None);
    }
    // 1. 同构前缀或一侧为空列表时按 CSS Transforms 1 短表恒等补齐逐项插值
    //    （无损保留 `%` 平移、多圈大角度旋转与不同长度的共享前缀变换列表）。
    let min_len = a.len().min(b.len());
    let all_match = (0..min_len).all(|i| transform_op_same_kind(a[i], b[i]));
    if all_match {
        let len = a.len().max(b.len());
        let mut out = Vec::with_capacity(len);
        let mut ok = true;
        for i in 0..len {
            let op_a = a
                .get(i)
                .copied()
                .unwrap_or_else(|| identity_transform_op(b[i]));
            let op_b = b
                .get(i)
                .copied()
                .unwrap_or_else(|| identity_transform_op(a[i]));
            if let Some(lerped) = interpolate_transform_op_pair(op_a, op_b, t) {
                out.push(lerped);
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            return Some(Some(Arc::from(out)));
        }
    }
    // 2. 纯像素可化矩阵列表走 CSS Transforms 1 QR 2D 分解。
    if let (Some(ma), Some(mb)) = (Mat2d::from_ops_px_only(a), Mat2d::from_ops_px_only(b))
        && let Some(mat_op) = interpolate_mat2d_qr(ma, mb, t)
    {
        return Some(Some(Arc::from([mat_op])));
    }
    // 3. CSS Transforms 1：奇异矩阵或含百分比不兼容列表按 50% 离散回退（保留过渡）。
    if t < 0.5 {
        Some(from.map(Arc::from))
    } else {
        Some(to.map(Arc::from))
    }
}

/// 构造单个 [`FilterOp`] 的 CSS Filter Effects 1 恒等对应值（用于短列表补齐）。
fn identity_filter_op(op: FilterOp) -> FilterOp {
    match op {
        FilterOp::Blur(_) => FilterOp::Blur(FixedPx::ZERO),
        FilterOp::Brightness(_) => FilterOp::Brightness(FixedFactor::ONE),
        FilterOp::Contrast(_) => FilterOp::Contrast(FixedFactor::ONE),
        FilterOp::Grayscale(_) => FilterOp::Grayscale(FixedFactor::ZERO),
        FilterOp::HueRotate(_) => FilterOp::HueRotate(FixedDeg::ZERO),
        FilterOp::Invert(_) => FilterOp::Invert(FixedFactor::ZERO),
        FilterOp::Opacity(_) => FilterOp::Opacity(FixedFactor::ONE),
        FilterOp::Saturate(_) => FilterOp::Saturate(FixedFactor::ONE),
        FilterOp::Sepia(_) => FilterOp::Sepia(FixedFactor::ZERO),
        FilterOp::DropShadow { .. } => FilterOp::DropShadow {
            offset_x: FixedPx::ZERO,
            offset_y: FixedPx::ZERO,
            blur_radius: FixedPx::ZERO,
            color: ColorRgba::TRANSPARENT,
        },
    }
}

fn interpolate_filter_op_pair(a: FilterOp, b: FilterOp, t: f64) -> Option<FilterOp> {
    let clamp01 = |f: FixedFactor| FixedFactor::from_f64(f.to_f64().clamp(0.0, 1.0));
    let non_neg = |f: FixedFactor| FixedFactor::from_f64(f.to_f64().max(0.0));
    match (a, b) {
        (FilterOp::Blur(x), FilterOp::Blur(y)) => {
            Some(FilterOp::Blur(interpolate_fixed_px(x, y, t, true)))
        }
        (FilterOp::Brightness(x), FilterOp::Brightness(y)) => Some(FilterOp::Brightness(non_neg(
            interpolate_fixed_factor(x, y, t),
        ))),
        (FilterOp::Contrast(x), FilterOp::Contrast(y)) => Some(FilterOp::Contrast(non_neg(
            interpolate_fixed_factor(x, y, t),
        ))),
        (FilterOp::Grayscale(x), FilterOp::Grayscale(y)) => Some(FilterOp::Grayscale(clamp01(
            interpolate_fixed_factor(x, y, t),
        ))),
        (FilterOp::HueRotate(x), FilterOp::HueRotate(y)) => {
            Some(FilterOp::HueRotate(interpolate_fixed_deg(x, y, t)))
        }
        (FilterOp::Invert(x), FilterOp::Invert(y)) => {
            Some(FilterOp::Invert(clamp01(interpolate_fixed_factor(x, y, t))))
        }
        (FilterOp::Opacity(x), FilterOp::Opacity(y)) => Some(FilterOp::Opacity(clamp01(
            interpolate_fixed_factor(x, y, t),
        ))),
        (FilterOp::Saturate(x), FilterOp::Saturate(y)) => Some(FilterOp::Saturate(non_neg(
            interpolate_fixed_factor(x, y, t),
        ))),
        (FilterOp::Sepia(x), FilterOp::Sepia(y)) => {
            Some(FilterOp::Sepia(clamp01(interpolate_fixed_factor(x, y, t))))
        }
        (
            FilterOp::DropShadow {
                offset_x: ax,
                offset_y: ay,
                blur_radius: ab,
                color: ac,
            },
            FilterOp::DropShadow {
                offset_x: bx,
                offset_y: by,
                blur_radius: bb,
                color: bc,
            },
        ) => Some(FilterOp::DropShadow {
            offset_x: interpolate_fixed_px(ax, bx, t, false),
            offset_y: interpolate_fixed_px(ay, by, t, false),
            blur_radius: interpolate_fixed_px(ab, bb, t, true),
            color: interpolate_color_oklab(ac, bc, t),
        }),
        _ => None,
    }
}

/// 按 CSS Filter Effects 1 连续插值两条 `filter` 链（公共前缀须同型，短列表以恒等算子补齐；不兼容返回 `None`）。
pub(crate) fn interpolate_filter_ops_cont(
    from: Option<&[FilterOp]>,
    to: Option<&[FilterOp]>,
    t: f64,
) -> Option<Option<Arc<[FilterOp]>>> {
    let a = from.unwrap_or(&[]);
    let b = to.unwrap_or(&[]);
    if a.is_empty() && b.is_empty() {
        return Some(None);
    }
    let len = a.len().max(b.len());
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let fa = a
            .get(i)
            .copied()
            .unwrap_or_else(|| identity_filter_op(b[i]));
        let fb = b
            .get(i)
            .copied()
            .unwrap_or_else(|| identity_filter_op(a[i]));
        let lerped = interpolate_filter_op_pair(fa, fb, t)?;
        out.push(lerped);
    }
    Some(Some(Arc::from(out)))
}

fn interpolate_clip_round(
    a: Option<ClipRoundRadii>,
    b: Option<ClipRoundRadii>,
    t: f64,
) -> Option<Option<ClipRoundRadii>> {
    if a.is_none() && b.is_none() {
        return Some(None);
    }
    let zero = ClipRoundRadii::default();
    let ra = a.unwrap_or(zero);
    let rb = b.unwrap_or(zero);
    let lerp_pair = |p1: (LengthPercentage, LengthPercentage),
                     p2: (LengthPercentage, LengthPercentage)|
     -> Option<(LengthPercentage, LengthPercentage)> {
        Some((
            interpolate_length_percentage(p1.0, p2.0, t, true)?,
            interpolate_length_percentage(p1.1, p2.1, t, true)?,
        ))
    };
    Some(Some(ClipRoundRadii {
        top_left: lerp_pair(ra.top_left, rb.top_left)?,
        top_right: lerp_pair(ra.top_right, rb.top_right)?,
        bottom_right: lerp_pair(ra.bottom_right, rb.bottom_right)?,
        bottom_left: lerp_pair(ra.bottom_left, rb.bottom_left)?,
    }))
}

fn interpolate_clip_radius(
    a: ClipShapeRadius,
    b: ClipShapeRadius,
    t: f64,
) -> Option<ClipShapeRadius> {
    match (a, b) {
        (ClipShapeRadius::Length(la), ClipShapeRadius::Length(lb)) => Some(
            ClipShapeRadius::Length(interpolate_length_percentage(la, lb, t, true)?),
        ),
        (x, y) if x == y => Some(x),
        _ => None,
    }
}

fn interpolate_object_pos(
    a: ObjectPositionVal,
    b: ObjectPositionVal,
    t: f64,
) -> Option<ObjectPositionVal> {
    Some(ObjectPositionVal {
        x: interpolate_length_percentage(a.x, b.x, t, false)?,
        y: interpolate_length_percentage(a.y, b.y, t, false)?,
    })
}

/// 按 CSS Shapes 1 连续插值 `clip-path`（同参考盒 + 同基础形状且多边形顶点数相等时返回 `Some`，否则 `None`）。
pub(crate) fn interpolate_clip_path_cont(
    from: Option<&ClipPathVal>,
    to: Option<&ClipPathVal>,
    t: f64,
) -> Option<Option<Arc<ClipPathVal>>> {
    if from.is_none() && to.is_none() {
        return Some(None);
    }
    let (Some(a), Some(b)) = (from, to) else {
        return None;
    };
    if a.reference_box != b.reference_box {
        return None;
    }
    let (Some(sa), Some(sb)) = (&a.shape, &b.shape) else {
        return None;
    };
    let shape = match (sa, sb) {
        (
            ClipBasicShape::Inset {
                top: t1,
                right: r1,
                bottom: b1,
                left: l1,
                round: rd1,
            },
            ClipBasicShape::Inset {
                top: t2,
                right: r2,
                bottom: b2,
                left: l2,
                round: rd2,
            },
        ) => Some(ClipBasicShape::Inset {
            top: interpolate_length_percentage(*t1, *t2, t, false)?,
            right: interpolate_length_percentage(*r1, *r2, t, false)?,
            bottom: interpolate_length_percentage(*b1, *b2, t, false)?,
            left: interpolate_length_percentage(*l1, *l2, t, false)?,
            round: interpolate_clip_round(*rd1, *rd2, t)?,
        }),
        (
            ClipBasicShape::Xywh {
                x: x1,
                y: y1,
                width: w1,
                height: h1,
                round: rd1,
            },
            ClipBasicShape::Xywh {
                x: x2,
                y: y2,
                width: w2,
                height: h2,
                round: rd2,
            },
        ) => Some(ClipBasicShape::Xywh {
            x: interpolate_length_percentage(*x1, *x2, t, false)?,
            y: interpolate_length_percentage(*y1, *y2, t, false)?,
            width: interpolate_length_percentage(*w1, *w2, t, true)?,
            height: interpolate_length_percentage(*h1, *h2, t, true)?,
            round: interpolate_clip_round(*rd1, *rd2, t)?,
        }),
        (
            ClipBasicShape::Rect {
                top: t1,
                right: r1,
                bottom: b1,
                left: l1,
                round: rd1,
            },
            ClipBasicShape::Rect {
                top: t2,
                right: r2,
                bottom: b2,
                left: l2,
                round: rd2,
            },
        ) => Some(ClipBasicShape::Rect {
            top: interpolate_lp_or_auto(*t1, *t2, t, false)?,
            right: interpolate_lp_or_auto(*r1, *r2, t, false)?,
            bottom: interpolate_lp_or_auto(*b1, *b2, t, false)?,
            left: interpolate_lp_or_auto(*l1, *l2, t, false)?,
            round: interpolate_clip_round(*rd1, *rd2, t)?,
        }),
        (
            ClipBasicShape::Circle {
                radius: r1,
                center: c1,
            },
            ClipBasicShape::Circle {
                radius: r2,
                center: c2,
            },
        ) => Some(ClipBasicShape::Circle {
            radius: interpolate_clip_radius(*r1, *r2, t)?,
            center: interpolate_object_pos(*c1, *c2, t)?,
        }),
        (
            ClipBasicShape::Ellipse {
                rx: rx1,
                ry: ry1,
                center: c1,
            },
            ClipBasicShape::Ellipse {
                rx: rx2,
                ry: ry2,
                center: c2,
            },
        ) => Some(ClipBasicShape::Ellipse {
            rx: interpolate_clip_radius(*rx1, *rx2, t)?,
            ry: interpolate_clip_radius(*ry1, *ry2, t)?,
            center: interpolate_object_pos(*c1, *c2, t)?,
        }),
        (
            ClipBasicShape::Polygon {
                fill_rule: fr1,
                points: p1,
            },
            ClipBasicShape::Polygon {
                fill_rule: fr2,
                points: p2,
            },
        ) if fr1 == fr2 && p1.len() == p2.len() => {
            let mut pts = Vec::with_capacity(p1.len());
            for (pt1, pt2) in p1.iter().zip(p2.iter()) {
                pts.push((
                    interpolate_length_percentage(pt1.0, pt2.0, t, false)?,
                    interpolate_length_percentage(pt1.1, pt2.1, t, false)?,
                ));
            }
            Some(ClipBasicShape::Polygon {
                fill_rule: *fr1,
                points: Arc::from(pts),
            })
        }
        _ => None,
    };
    shape.map(|shape| {
        Some(Arc::new(ClipPathVal {
            reference_box: a.reference_box,
            shape: Some(shape),
        }))
    })
}

fn breadth_to_lp(b: GridTrackBreadth) -> Option<LengthPercentage> {
    match b {
        GridTrackBreadth::Px(px) => Some(LengthPercentage::Px(px)),
        GridTrackBreadth::Percent(pct) => Some(LengthPercentage::Percent(pct)),
        GridTrackBreadth::Calc { percent, px } => Some(LengthPercentage::Calc { percent, px }),
        _ => None,
    }
}

fn lp_to_breadth(lp: LengthPercentage) -> GridTrackBreadth {
    match lp {
        LengthPercentage::Px(px) => GridTrackBreadth::Px(px),
        LengthPercentage::Percent(pct) => GridTrackBreadth::Percent(pct),
        LengthPercentage::Calc { percent, px } => GridTrackBreadth::Calc { percent, px },
        LengthPercentage::Math(id) => GridTrackBreadth::Math(id),
    }
}

fn interpolate_grid_breadth(
    a: GridTrackBreadth,
    b: GridTrackBreadth,
    t: f64,
) -> Option<GridTrackBreadth> {
    match (a, b) {
        (GridTrackBreadth::Fr(fa), GridTrackBreadth::Fr(fb)) => {
            let v = interpolate_fixed_factor(fa, fb, t);
            Some(GridTrackBreadth::Fr(FixedFactor::from_f64(
                v.to_f64().max(0.0),
            )))
        }
        _ => {
            let la = breadth_to_lp(a)?;
            let lb = breadth_to_lp(b)?;
            Some(lp_to_breadth(interpolate_length_percentage(
                la, lb, t, true,
            )?))
        }
    }
}

fn interpolate_grid_track_size(
    a: GridTrackSize,
    b: GridTrackSize,
    t: f64,
) -> Option<GridTrackSize> {
    match (a, b) {
        (GridTrackSize::Breadth(lhs), GridTrackSize::Breadth(rhs)) => Some(GridTrackSize::Breadth(
            interpolate_grid_breadth(lhs, rhs, t)?,
        )),
        (GridTrackSize::MinMax(a1, a2), GridTrackSize::MinMax(b1, b2)) => {
            Some(GridTrackSize::MinMax(
                interpolate_grid_breadth(a1, b1, t)?,
                interpolate_grid_breadth(a2, b2, t)?,
            ))
        }
        (GridTrackSize::FitContent(la), GridTrackSize::FitContent(lb)) => Some(
            GridTrackSize::FitContent(interpolate_length_percentage(la, lb, t, true)?),
        ),
        _ => None,
    }
}

/// 按 CSS Grid Layout 2 连续插值等长网格模板轨道列表（核心支持 `grid-template-rows: 0fr <-> 1fr` 折叠动画）。
pub(crate) fn interpolate_grid_tracks_cont(
    from: Option<&[GridTrackEntry]>,
    to: Option<&[GridTrackEntry]>,
    t: f64,
) -> Option<Option<Arc<[GridTrackEntry]>>> {
    if from.is_none() && to.is_none() {
        return Some(None);
    }
    let (Some(a), Some(b)) = (from, to) else {
        return None;
    };
    if a.len() != b.len() {
        return None;
    }
    let mut out = Vec::with_capacity(a.len());
    for (ea, eb) in a.iter().zip(b.iter()) {
        match (ea, eb) {
            (GridTrackEntry::Single(sa), GridTrackEntry::Single(sb)) => {
                let lerped = interpolate_grid_track_size(*sa, *sb, t)?;
                out.push(GridTrackEntry::Single(lerped));
            }
            (
                GridTrackEntry::Repeat {
                    count: ca,
                    tracks: ta,
                    line_names: ln,
                },
                GridTrackEntry::Repeat {
                    count: cb,
                    tracks: tb,
                    ..
                },
            ) if ca == cb && ta.len() == tb.len() => {
                let mut sub = Vec::with_capacity(ta.len());
                for (sa, sb) in ta.iter().zip(tb.iter()) {
                    let lerped = interpolate_grid_track_size(*sa, *sb, t)?;
                    sub.push(lerped);
                }
                out.push(GridTrackEntry::Repeat {
                    count: *ca,
                    tracks: Arc::from(sub),
                    line_names: Arc::clone(ln),
                });
            }
            _ => return None,
        }
    }
    Some(Some(Arc::from(out)))
}

fn gcd_usize(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

fn repeatable_list_len(a: usize, b: usize) -> Option<usize> {
    let lcm = (a / gcd_usize(a, b)).checked_mul(b)?;
    (lcm <= 64).then_some(lcm)
}

/// 按 CSS Values 4 可重复列表规则连续插值 `mask-position` 列表。
pub(crate) fn interpolate_mask_positions_cont(
    from: Option<&[ObjectPositionVal]>,
    to: Option<&[ObjectPositionVal]>,
    t: f64,
) -> Option<Option<Arc<[ObjectPositionVal]>>> {
    let default_slice = [MaskLayers::DEFAULT_POSITION];
    let a = from.unwrap_or(&default_slice);
    let b = to.unwrap_or(&default_slice);
    let len = repeatable_list_len(a.len(), b.len())?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let pa = a[i % a.len()];
        let pb = b[i % b.len()];
        let x = interpolate_length_percentage(pa.x, pb.x, t, false)?;
        let y = interpolate_length_percentage(pa.y, pb.y, t, false)?;
        out.push(ObjectPositionVal { x, y });
    }
    if out.len() == 1 && out[0] == MaskLayers::DEFAULT_POSITION {
        Some(None)
    } else {
        Some(Some(Arc::from(out)))
    }
}

/// 按 CSS Values 4 可重复列表规则连续插值 `mask-size` 列表（`cover`/`contain`/`auto` 组合不兼容时返回 `None` 走离散）。
pub(crate) fn interpolate_mask_sizes_cont(
    from: Option<&[BackgroundSizeLayer]>,
    to: Option<&[BackgroundSizeLayer]>,
    t: f64,
) -> Option<Option<Arc<[BackgroundSizeLayer]>>> {
    let default_slice = [BackgroundSizeLayer::default()];
    let a = from.unwrap_or(&default_slice);
    let b = to.unwrap_or(&default_slice);
    let len = repeatable_list_len(a.len(), b.len())?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let sa = a[i % a.len()];
        let sb = b[i % b.len()];
        let next = match (sa, sb) {
            (BackgroundSizeLayer::Explicit(aw, ah), BackgroundSizeLayer::Explicit(bw, bh)) => {
                BackgroundSizeLayer::Explicit(
                    interpolate_lp_or_auto(aw, bw, t, true)?,
                    interpolate_lp_or_auto(ah, bh, t, true)?,
                )
            }
            (x, y) if x == y => x,
            _ => return None,
        };
        out.push(next);
    }
    if out.len() == 1 && out[0] == BackgroundSizeLayer::default() {
        Some(None)
    } else {
        Some(Some(Arc::from(out)))
    }
}

/// 尝试连续插值已注册 `@property` 的自定义属性计算值文本（支持 `<number>`、`<px>`、`<%>`、`<deg>` 与 `<color>`）。
pub(crate) fn interpolate_custom_prop_value_cont(
    from: &CustomPropValue,
    to: &CustomPropValue,
    t: f64,
) -> Option<CustomPropValue> {
    let (CustomPropValue::Valid(a), CustomPropValue::Valid(b)) = (from, to) else {
        return None;
    };
    let (ta, tb) = (a.trim(), b.trim());
    // 1. 纯无单位数值。
    if let (Ok(na), Ok(nb)) = (ta.parse::<f64>(), tb.parse::<f64>())
        && na.is_finite()
        && nb.is_finite()
    {
        let v = na + (nb - na) * t;
        return Some(CustomPropValue::Valid(
            format!("{v:.6}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_owned(),
        ));
    }
    // 2. 同单位长度/百分比/角度（`px`/`%`/`deg`）。
    for unit in ["px", "%", "deg"] {
        if let (Some(sa), Some(sb)) = (ta.strip_suffix(unit), tb.strip_suffix(unit))
            && let (Ok(na), Ok(nb)) = (sa.trim().parse::<f64>(), sb.trim().parse::<f64>())
            && na.is_finite()
            && nb.is_finite()
        {
            let v = na + (nb - na) * t;
            let num = format!("{v:.4}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_owned();
            return Some(CustomPropValue::Valid(format!("{num}{unit}")));
        }
    }
    // 3. 标准颜色文本（经 `parse_value` 或静态解析器 + Oklab 插值）。
    #[cfg(feature = "runtime-css")]
    let parsed_colors = (
        zenui_css_value_parse::value::parse_value(ta).ok(),
        zenui_css_value_parse::value::parse_value(tb).ok(),
    );
    #[cfg(not(feature = "runtime-css"))]
    let parsed_colors = (
        super::static_value_parse::parse_static_css_value(ta),
        super::static_value_parse::parse_static_css_value(tb),
    );
    if let (Some(va), Some(vb)) = parsed_colors
        && let (Some(ca), Some(cb)) = (parse_simple_color(&va), parse_simple_color(&vb))
    {
        let c = interpolate_color_oklab(ca, cb, t);
        let [r, g, b_ch, a_ch] = c.to_array();
        return Some(if a_ch == 255 {
            CustomPropValue::Valid(format!("rgb({r}, {g}, {b_ch})"))
        } else {
            CustomPropValue::Valid(format!(
                "rgba({r}, {g}, {b_ch}, {:.4})",
                f64::from(a_ch) / 255.0
            ))
        });
    }
    None
}

fn parse_simple_color(v: &zenui_css_ir::value::CssValue) -> Option<ColorRgba> {
    let ctx = super::color_eval::ColorEvalCtx {
        current_color: super::color_eval::EvaluatedColor::from_rgba8(ColorRgba::BLACK),
        system_colors: super::facts::SystemColorPalette::light(),
        used_color_scheme: super::types::ColorSchemePref::Light,
        calc: super::calc_eval::CalcContext {
            root_font_size_px: 16.0,
            elem_font_size_px: 16.0,
            root_line_height_px: 19.2,
            elem_line_height_px: 19.2,
            viewport_width_px: 1280.0,
            viewport_height_px: 720.0,
            container_width_px: None,
            container_height_px: None,
            cq_w_is_viewport_fallback: false,
            cq_h_is_viewport_fallback: false,
            track_viewport_use: false,
            text_scale: 1.0,
            scale_absolute_lengths: false,
            percent_basis_px: None,
        },
    };
    super::color_eval::eval_css_color(v, &ctx).map(|c| c.to_rgba8())
}

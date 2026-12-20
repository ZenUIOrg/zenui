//! 场景绘制变换矩阵、级联有序变换管线与 2D 变换插值。
//!
//! 从 `motion` 拆出纯变换数学：[`PaintMatrix`]、[`CascadeTransform`]、[`SampledTransform`]
//! 以及 CSS Transforms 1 兼容的匹配操作列插值与 QR 矩阵分解插值（不可逆奇异矩阵按规范回退离散插值）。

use std::sync::Arc;

use zenui_style::PaintTransform;
use zenui_style::cascade::{
    FixedDeg, FixedFactor, FixedPercent, FixedPx, LengthPercentage, Transform2dOp,
};

use crate::layout::geometry::{Point, Rect};

/// 一个 `PaintEntry` 的 2D 仿射变换：内容坐标 → 场景坐标。
///
/// 与 kurbo 的 `Affine` 分量顺序一致：`x' = a·x + c·y + tx`，
/// `y' = b·x + d·y + ty`。场景用它在发射阶段合成祖先变换，绘制与 damage
/// 用同一份矩阵。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaintMatrix {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    tx: f32,
    ty: f32,
}

impl PaintMatrix {
    /// 恒等变换。
    pub(crate) const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    /// 纯平移。
    pub(crate) const fn translate(x: f32, y: f32) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx: x,
            ty: y,
        }
    }

    /// 以原点 `(0, 0)` 为基准缩放（供级联有序变换列组合后统一包裹 `origin`）。
    fn scale_origin(sx: f32, sy: f32) -> Self {
        Self {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// 以原点 `(0, 0)` 为基准旋转（供级联有序变换列组合后统一包裹 `origin`）。
    fn rotate_origin(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// 双轴错切矩阵（CSS `skew(ax, ay)`：`x' = x + tan(ax)·y`，`y' = tan(ay)·x + y`）。
    fn skew_origin(tan_x: f32, tan_y: f32) -> Self {
        Self {
            a: 1.0,
            b: tan_y,
            c: tan_x,
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// 通用 2D 仿射矩阵（CSS `matrix(a, b, c, d, e, f)`）。
    const fn affine(a: f32, b: f32, c: f32, d: f32, tx: f32, ty: f32) -> Self {
        Self { a, b, c, d, tx, ty }
    }

    /// X 轴错切矩阵（供 2D 仿射分解插值重组合）。
    fn skew_x_origin(skew_x: f32) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: skew_x,
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// 将局部矩阵围绕 `origin` 包裹为 `T(origin) * local * T(-origin)`；非有限结果安全坍缩为零缩放。
    fn around_origin(local: Self, origin: Point) -> Self {
        if !is_finite_matrix(local) {
            return Self::scale_origin(0.0, 0.0);
        }
        if local.is_identity() {
            return Self::IDENTITY;
        }
        let out = Self::translate(origin.x, origin.y)
            .then(local)
            .then(Self::translate(-origin.x, -origin.y));
        if is_finite_matrix(out) {
            out
        } else {
            Self::scale_origin(0.0, 0.0)
        }
    }

    /// 以 `origin` 为原点缩放；`sx`/`sy` 是倍数。
    fn scale_at(origin: Point, sx: f32, sy: f32) -> Self {
        Self {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            tx: origin.x * (1.0 - sx),
            ty: origin.y * (1.0 - sy),
        }
    }

    /// 以 `origin` 为原点旋转；角度是弧度。
    fn rotate_at(origin: Point, radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            tx: origin.x - cos * origin.x + sin * origin.y,
            ty: origin.y - sin * origin.x - cos * origin.y,
        }
    }

    /// 先应用 `other`，再应用 `self`（任何非有限分量安全坍缩为零缩放矩阵）。
    pub(crate) fn then(self, other: Self) -> Self {
        let out = Self {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            tx: self.a * other.tx + self.c * other.ty + self.tx,
            ty: self.b * other.tx + self.d * other.ty + self.ty,
        };
        if is_finite_matrix(out) {
            out
        } else {
            Self::scale_origin(0.0, 0.0)
        }
    }

    /// 元素声明的绘制变换：先绕 `origin` 缩放与旋转，再平移。
    pub(crate) fn from_transform(transform: PaintTransform, origin: Point) -> Self {
        if transform.is_identity() {
            return Self::IDENTITY;
        }
        let out = Self::translate(transform.translate_x(), transform.translate_y())
            .then(Self::rotate_at(
                origin,
                transform.rotate_degrees().to_radians(),
            ))
            .then(Self::scale_at(
                origin,
                transform.scale_x(),
                transform.scale_y(),
            ));
        if is_finite_matrix(out) {
            out
        } else {
            Self::scale_origin(0.0, 0.0)
        }
    }

    /// overlay 进入中间帧：从略小的尺寸落到最终尺寸。
    ///
    /// 只缩放不位移：缩放围绕放置原点、向矩形内部收敛，内容始终落在最终
    /// 矩形的裁剪里，不会在进入阶段被自己的稳定裁剪切掉一条边。
    pub(super) fn overlay_enter(origin: Point, progress: f32) -> Self {
        let scale = 0.94 + 0.06 * progress;
        Self::scale_at(origin, scale, scale)
    }

    /// overlay 退出中间帧：向放置原点缩小；淡出由调用方乘到不透明度上。
    pub(super) fn overlay_exit(origin: Point, progress: f32) -> Self {
        let scale = 1.0 - 0.06 * progress;
        Self::scale_at(origin, scale, scale)
    }

    /// 把一个矩形映射成其四个角点的轴对齐包围盒。
    pub(crate) fn map_rect(self, rect: Rect) -> Rect {
        let points = [
            self.map_point(Point::new(rect.x, rect.y)),
            self.map_point(Point::new(rect.right(), rect.y)),
            self.map_point(Point::new(rect.x, rect.bottom())),
            self.map_point(Point::new(rect.right(), rect.bottom())),
        ];
        let mut left = points[0].x;
        let mut top = points[0].y;
        let mut right = points[0].x;
        let mut bottom = points[0].y;
        for point in &points[1..] {
            left = left.min(point.x);
            top = top.min(point.y);
            right = right.max(point.x);
            bottom = bottom.max(point.y);
        }
        let width = right - left;
        let height = bottom - top;
        if left.is_finite() && top.is_finite() && width.is_finite() && height.is_finite() {
            Rect::new(left, top, width, height)
        } else {
            Rect::new(0.0, 0.0, 0.0, 0.0)
        }
    }

    /// 从与 `kurbo::Affine` 相同顺序的 6 分量构造仿射矩阵。
    #[allow(dead_code)]
    pub(crate) const fn from_components(c: [f32; 6]) -> Self {
        Self {
            a: c[0],
            b: c[1],
            c: c[2],
            d: c[3],
            tx: c[4],
            ty: c[5],
        }
    }

    /// 映射单个 2D 点。
    pub(crate) fn map_point(self, point: Point) -> Point {
        Point::new(
            self.a * point.x + self.c * point.y + self.tx,
            self.b * point.x + self.d * point.y + self.ty,
        )
    }

    /// 2D 仿射求逆（以 `f64` 求行列式；奇异矩阵或非有限结果返回 `None`）。
    pub(crate) fn inverse(self) -> Option<Self> {
        let a = f64::from(self.a);
        let b = f64::from(self.b);
        let c = f64::from(self.c);
        let d = f64::from(self.d);
        let tx = f64::from(self.tx);
        let ty = f64::from(self.ty);
        let det = a * d - b * c;
        if !det.is_finite() || det.abs() <= 1e-12 {
            return None;
        }
        let inv_det = 1.0 / det;
        let ia = (d * inv_det) as f32;
        let ib = (-b * inv_det) as f32;
        let ic = (-c * inv_det) as f32;
        let id = (a * inv_det) as f32;
        let itx = ((c * ty - d * tx) * inv_det) as f32;
        let ity = ((b * tx - a * ty) * inv_det) as f32;
        let inv = Self {
            a: ia,
            b: ib,
            c: ic,
            d: id,
            tx: itx,
            ty: ity,
        };
        is_finite_matrix(inv).then_some(inv)
    }

    /// 与 kurbo 的 `Affine::new` 相同的分量顺序；绘制按窗口 scale 缩放一次。
    pub(crate) const fn components(self) -> [f32; 6] {
        [self.a, self.b, self.c, self.d, self.tx, self.ty]
    }

    /// 转为 `kurbo::Affine`（逻辑坐标系）。
    pub(crate) fn to_kurbo(self) -> vello_gpu::kurbo::Affine {
        vello_gpu::kurbo::Affine::new([
            f64::from(self.a),
            f64::from(self.b),
            f64::from(self.c),
            f64::from(self.d),
            f64::from(self.tx),
            f64::from(self.ty),
        ])
    }

    /// 所有 6 个分量均为有限实数。
    #[allow(dead_code)]
    pub(crate) fn is_finite(self) -> bool {
        is_finite_matrix(self)
    }

    /// 是否不含旋转与错切（仅平移/缩放/轴对齐镜像）。
    #[allow(dead_code)]
    pub(crate) fn is_axis_aligned(self) -> bool {
        self.b == 0.0 && self.c == 0.0
    }

    /// 是否为纯平移（无缩放/旋转/错切）。
    #[allow(dead_code)]
    pub(crate) fn is_pure_translation(self) -> bool {
        self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0
    }

    /// 旋转、错切、非单位缩放或亚像素平移所需的世界空间抗锯齿保守外扩（逻辑像素）。
    ///
    /// 整数平移与恒等变换返回 `0.0`，保持轴对齐矩形 damage 紧凑；任意旋转/错切/缩放/亚像素
    /// 变换返回 `1.0`（在 100%–200%+ DPI 下恒覆盖至少 1 物理像素的抗锯齿采样边缘）。
    #[allow(dead_code)]
    pub(crate) fn world_aa_margin(self) -> f32 {
        if self.is_pure_translation() && self.tx.fract() == 0.0 && self.ty.fract() == 0.0 {
            0.0
        } else {
            1.0
        }
    }

    /// 是否是恒等变换；编码可以跳过设置变换。
    pub(crate) fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }
}

fn canonical_f32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0_f32.to_bits()
    } else {
        value.to_bits()
    }
}

/// 保留声明顺序与百分比基数的 CSS 2D 级联变换管线（`[translate?, rotate?, scale?, ...transform]`）
/// 或中途改目标时按当前边框盒拍平的无损 2D 仿射矩阵快照。
///
/// 避免在布局前以 `0.0` 解析百分比或把非交换矩阵压扁成标量，也不受 `i16` 缩放截断影响；
/// 中途改目标的 `Matrix` 分支以无损分量存储，确保奇异/负行列式/越界回弹状态不经分解失真。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CascadeTransform {
    /// 声明顺序保留的原始变换操作列。
    Ops(Arc<[Transform2dOp]>),
    /// 中途重定目标且操作列变体不一致时的无损 2D 仿射局部矩阵（规范化 `f32` 位模式）。
    Matrix([u32; 6]),
}

impl CascadeTransform {
    pub(crate) fn new(ops: Arc<[Transform2dOp]>) -> Self {
        Self::Ops(ops)
    }

    pub(super) fn from_matrix(matrix: PaintMatrix) -> Self {
        let [a, b, c, d, tx, ty] = matrix.components();
        Self::Matrix([
            canonical_f32_bits(a),
            canonical_f32_bits(b),
            canonical_f32_bits(c),
            canonical_f32_bits(d),
            canonical_f32_bits(tx),
            canonical_f32_bits(ty),
        ])
    }

    pub(crate) fn ops(&self) -> Option<&[Transform2dOp]> {
        match self {
            Self::Ops(ops) => Some(ops),
            Self::Matrix(_) => None,
        }
    }

    fn eval_local(&self, rect: Rect) -> PaintMatrix {
        match self {
            Self::Ops(ops) => {
                let mut local = PaintMatrix::IDENTITY;
                for &op in ops.iter() {
                    let step = match op {
                        Transform2dOp::Translate(dx, dy) => PaintMatrix::translate(
                            dx.resolve_px(rect.width),
                            dy.resolve_px(rect.height),
                        ),
                        Transform2dOp::Rotate(deg) => {
                            PaintMatrix::rotate_origin(deg.to_f64_deg().to_radians() as f32)
                        }
                        Transform2dOp::Scale(sx, sy) => {
                            PaintMatrix::scale_origin(sx.to_f32(), sy.to_f32())
                        }
                        Transform2dOp::Skew(dx, dy) => {
                            safe_skew_matrix(dx.to_f64_deg(), dy.to_f64_deg())
                        }
                        Transform2dOp::Matrix { a, b, c, d, e, f } => PaintMatrix::affine(
                            a.to_f32(),
                            b.to_f32(),
                            c.to_f32(),
                            d.to_f32(),
                            e.to_f32_px(),
                            f.to_f32_px(),
                        ),
                    };
                    local = local.then(step);
                    if !is_finite_matrix(local) {
                        return PaintMatrix::scale_origin(0.0, 0.0);
                    }
                }
                local
            }
            Self::Matrix(bits) => {
                let m = PaintMatrix {
                    a: f32::from_bits(bits[0]),
                    b: f32::from_bits(bits[1]),
                    c: f32::from_bits(bits[2]),
                    d: f32::from_bits(bits[3]),
                    tx: f32::from_bits(bits[4]),
                    ty: f32::from_bits(bits[5]),
                };
                if is_finite_matrix(m) {
                    m
                } else {
                    PaintMatrix::scale_origin(0.0, 0.0)
                }
            }
        }
    }
}

/// 采样后的元素自身绘制变换：发射阶段在拿到最终边框盒 `rect` 与 `origin` 后求值为 [`PaintMatrix`]。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SampledTransform {
    /// 旧标量 TRS 变换（零堆分配）。
    Legacy(PaintTransform),
    /// 级联有序变换列（支持百分比、`calc()`、声明顺序与无截断 `f32` 缩放）。
    Cascade(CascadeTransform),
    /// 级联变换过渡中间帧，按最终 `rect` 求值并插值（保留三次贝塞尔越界回弹进度）。
    Blend {
        from: Option<CascadeTransform>,
        from_legacy: PaintTransform,
        to: Option<CascadeTransform>,
        to_legacy: PaintTransform,
        progress: f32,
    },
}

impl SampledTransform {
    pub(crate) fn from_pair(legacy: PaintTransform, cascade: Option<CascadeTransform>) -> Self {
        match cascade {
            Some(tf) => Self::Cascade(tf),
            None => Self::Legacy(legacy),
        }
    }

    /// 在最终边框盒 `rect` 与变换原点 `origin` 下求值为 [`PaintMatrix`]。
    pub(crate) fn to_matrix(&self, rect: Rect, origin: Point) -> PaintMatrix {
        match self {
            Self::Legacy(tf) => PaintMatrix::from_transform(*tf, origin),
            Self::Cascade(tf) => PaintMatrix::around_origin(tf.eval_local(rect), origin),
            Self::Blend {
                from,
                from_legacy,
                to,
                to_legacy,
                progress,
            } => {
                // 不截断有限的越界进度（如 `cubic-bezier(0.34, 1.56, 0.64, 1)` 的 `<0`/`>1` 回弹）。
                let progress = if progress.is_finite() { *progress } else { 1.0 };
                let local = interpolate_transform_local(
                    from.as_ref(),
                    *from_legacy,
                    to.as_ref(),
                    *to_legacy,
                    rect,
                    progress,
                );
                PaintMatrix::around_origin(local, origin)
            }
        }
    }
}

fn local_matrix_of(
    cascade: Option<&CascadeTransform>,
    legacy: PaintTransform,
    rect: Rect,
) -> PaintMatrix {
    if let Some(tf) = cascade {
        return tf.eval_local(rect);
    }
    if legacy.is_identity() {
        return PaintMatrix::IDENTITY;
    }
    PaintMatrix::translate(legacy.translate_x(), legacy.translate_y())
        .then(PaintMatrix::rotate_origin(
            legacy.rotate_degrees().to_radians(),
        ))
        .then(PaintMatrix::scale_origin(
            legacy.scale_x(),
            legacy.scale_y(),
        ))
}

fn is_singular_linear(m: PaintMatrix) -> bool {
    let det = m.a * m.d - m.b * m.c;
    !det.is_finite() || det.abs() <= 1e-6
}

fn ops_match_variants(a: &[Transform2dOp], b: &[Transform2dOp]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(lhs, rhs)| {
            matches!(
                (lhs, rhs),
                (Transform2dOp::Translate(..), Transform2dOp::Translate(..))
                    | (Transform2dOp::Rotate(..), Transform2dOp::Rotate(..))
                    | (Transform2dOp::Scale(..), Transform2dOp::Scale(..))
                    | (Transform2dOp::Skew(..), Transform2dOp::Skew(..))
            )
        })
}

fn eval_interpolated_matching_ops(
    from: &[Transform2dOp],
    to: &[Transform2dOp],
    rect: Rect,
    progress: f32,
) -> PaintMatrix {
    let mut local = PaintMatrix::IDENTITY;
    for (&lhs, &rhs) in from.iter().zip(to.iter()) {
        let step = match (lhs, rhs) {
            (Transform2dOp::Translate(fx, fy), Transform2dOp::Translate(tx, ty)) => {
                let x = fx.resolve_px(rect.width);
                let y = fy.resolve_px(rect.height);
                let nx = tx.resolve_px(rect.width);
                let ny = ty.resolve_px(rect.height);
                PaintMatrix::translate(x + (nx - x) * progress, y + (ny - y) * progress)
            }
            (Transform2dOp::Rotate(fd), Transform2dOp::Rotate(td)) => {
                let a = fd.to_f64_deg();
                let b = td.to_f64_deg();
                let deg = a + (b - a) * f64::from(progress);
                PaintMatrix::rotate_origin(deg.to_radians() as f32)
            }
            (Transform2dOp::Scale(fsx, fsy), Transform2dOp::Scale(tsx, tsy)) => {
                let sx = fsx.to_f32() + (tsx.to_f32() - fsx.to_f32()) * progress;
                let sy = fsy.to_f32() + (tsy.to_f32() - fsy.to_f32()) * progress;
                PaintMatrix::scale_origin(sx, sy)
            }
            (Transform2dOp::Skew(fx, fy), Transform2dOp::Skew(tx, ty)) => {
                let dx =
                    fx.to_f64_deg() + (tx.to_f64_deg() - fx.to_f64_deg()) * f64::from(progress);
                let dy =
                    fy.to_f64_deg() + (ty.to_f64_deg() - fy.to_f64_deg()) * f64::from(progress);
                safe_skew_matrix(dx, dy)
            }
            _ => PaintMatrix::IDENTITY,
        };
        local = local.then(step);
        if !is_finite_matrix(local) {
            return PaintMatrix::scale_origin(0.0, 0.0);
        }
    }
    local
}

fn is_finite_matrix(m: PaintMatrix) -> bool {
    m.components().iter().all(|v| v.is_finite())
}

/// 统一静态与插值路径的 `skew()` 奇异角防护（`±90deg mod 180deg` 或非有限正切安全坍缩为零缩放）。
fn safe_skew_matrix(dx_deg: f64, dy_deg: f64) -> PaintMatrix {
    let safe_tan = |d: f64| -> Option<f32> {
        if !d.is_finite() || (d.rem_euclid(180.0) - 90.0).abs() < 1e-5 {
            return None;
        }
        let t = d.to_radians().tan() as f32;
        t.is_finite().then_some(t)
    };
    match (safe_tan(dx_deg), safe_tan(dy_deg)) {
        (Some(tx), Some(ty)) => PaintMatrix::skew_origin(tx, ty),
        _ => PaintMatrix::scale_origin(0.0, 0.0),
    }
}

fn identity_op_for(op: Transform2dOp) -> Transform2dOp {
    match op {
        Transform2dOp::Translate(..) => Transform2dOp::Translate(
            LengthPercentage::Px(FixedPx::ZERO),
            LengthPercentage::Px(FixedPx::ZERO),
        ),
        Transform2dOp::Rotate(..) => Transform2dOp::Rotate(FixedDeg::ZERO),
        Transform2dOp::Scale(..) => Transform2dOp::Scale(FixedFactor::ONE, FixedFactor::ONE),
        Transform2dOp::Skew(..) => Transform2dOp::Skew(FixedDeg::ZERO, FixedDeg::ZERO),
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

/// 2D 仿射矩阵分解（CSS Transforms 1 QR 分解）：`(tx, ty, sx, sy, angle, skew_x)`。
fn decompose_2d(m: PaintMatrix) -> (f32, f32, f32, f32, f32, f32) {
    let mut row0 = [m.a, m.b];
    let mut row1 = [m.c, m.d];
    let mut sx = (row0[0] * row0[0] + row0[1] * row0[1]).sqrt();
    if sx <= 1e-6 {
        let sy = (row1[0] * row1[0] + row1[1] * row1[1]).sqrt();
        let angle = if sy > 1e-6 {
            (-row1[0]).atan2(row1[1])
        } else {
            0.0
        };
        return (m.tx, m.ty, 0.0, sy, angle, 0.0);
    }
    row0[0] /= sx;
    row0[1] /= sx;
    let mut skew = row0[0] * row1[0] + row0[1] * row1[1];
    row1[0] -= row0[0] * skew;
    row1[1] -= row0[1] * skew;
    let sy = (row1[0] * row1[0] + row1[1] * row1[1]).sqrt();
    if sy > 1e-6 {
        row1[0] /= sy;
        row1[1] /= sy;
        skew /= sy;
    }
    if row0[0] * row1[1] - row0[1] * row1[0] < 0.0 {
        row0[0] = -row0[0];
        row0[1] = -row0[1];
        sx = -sx;
        skew = -skew;
    }
    let angle = row0[1].atan2(row0[0]);
    (m.tx, m.ty, sx, sy, angle, skew)
}

pub(super) fn interpolate_transform_local(
    from: Option<&CascadeTransform>,
    from_legacy: PaintTransform,
    to: Option<&CascadeTransform>,
    to_legacy: PaintTransform,
    rect: Rect,
    progress: f32,
) -> PaintMatrix {
    // 严格保留端点精确矩阵（同时不对 `< 0` / `> 1` 越界回弹截断）。
    if progress == 0.0 {
        return local_matrix_of(from, from_legacy, rect);
    }
    if progress == 1.0 {
        return local_matrix_of(to, to_legacy, rect);
    }
    match (
        from.and_then(CascadeTransform::ops),
        to.and_then(CascadeTransform::ops),
    ) {
        (Some(f), Some(t)) if ops_match_variants(f, t) => {
            return eval_interpolated_matching_ops(f, t, rect, progress);
        }
        (None, Some(t))
            if from.is_none() && from_legacy.is_identity() && ops_match_variants(t, t) =>
        {
            let zeros: Vec<Transform2dOp> = t.iter().copied().map(identity_op_for).collect();
            return eval_interpolated_matching_ops(&zeros, t, rect, progress);
        }
        (Some(f), None) if to.is_none() && to_legacy.is_identity() && ops_match_variants(f, f) => {
            let zeros: Vec<Transform2dOp> = f.iter().copied().map(identity_op_for).collect();
            return eval_interpolated_matching_ops(f, &zeros, rect, progress);
        }
        _ => {}
    }
    let m0 = local_matrix_of(from, from_legacy, rect);
    let m1 = local_matrix_of(to, to_legacy, rect);
    // CSS Transforms 1：任一端矩阵不可逆（奇异）时回退离散插值，避免 QR 分解丢失零空间或翻转方向。
    if is_singular_linear(m0) || is_singular_linear(m1) {
        return if progress < 0.5 { m0 } else { m1 };
    }
    let (tx0, ty0, sx0, sy0, mut a0, sk0) = decompose_2d(m0);
    let (tx1, ty1, sx1, sy1, mut a1, sk1) = decompose_2d(m1);
    let pi = std::f32::consts::PI;
    if a1 - a0 > pi {
        a0 += 2.0 * pi;
    } else if a0 - a1 > pi {
        a1 += 2.0 * pi;
    }
    let tx = tx0 + (tx1 - tx0) * progress;
    let ty = ty0 + (ty1 - ty0) * progress;
    let sx = sx0 + (sx1 - sx0) * progress;
    let sy = sy0 + (sy1 - sy0) * progress;
    let angle = a0 + (a1 - a0) * progress;
    let skew = sk0 + (sk1 - sk0) * progress;
    PaintMatrix::translate(tx, ty)
        .then(PaintMatrix::rotate_origin(angle))
        .then(PaintMatrix::skew_x_origin(skew))
        .then(PaintMatrix::scale_origin(sx, sy))
}

/// 尝试将线性可组合的 `LengthPercentage` 变换过渡拍平，避免中途改目标时递归嵌套 `Blend`。
fn lerp_linear_lp(a: LengthPercentage, b: LengthPercentage, t: f32) -> Option<LengthPercentage> {
    let split = |lp: LengthPercentage| -> Option<(f64, f64)> {
        match lp {
            LengthPercentage::Px(px) => Some((0.0, px.to_f64_px())),
            LengthPercentage::Percent(p) => Some((p.to_f64_percent(), 0.0)),
            LengthPercentage::Calc { percent, px } => {
                Some((percent.to_f64_percent(), px.to_f64_px()))
            }
            LengthPercentage::Math(_) => None,
        }
    };
    let (p0, x0) = split(a)?;
    let (p1, x1) = split(b)?;
    let t = f64::from(t);
    let p = p0 + (p1 - p0) * t;
    let x = x0 + (x1 - x0) * t;
    if p.abs() <= 1e-9 {
        Some(LengthPercentage::Px(FixedPx::from_f64_px(x)))
    } else if x.abs() <= 1e-9 {
        Some(LengthPercentage::Percent(FixedPercent::from_f64_percent(p)))
    } else {
        Some(LengthPercentage::Calc {
            percent: FixedPercent::from_f64_percent(p),
            px: FixedPx::from_f64_px(x),
        })
    }
}

pub(super) fn flatten_matching_cascade_blend(
    from: Option<&CascadeTransform>,
    from_legacy: PaintTransform,
    to: Option<&CascadeTransform>,
    to_legacy: PaintTransform,
    progress: f32,
) -> Option<CascadeTransform> {
    let (lhs, rhs): (Vec<Transform2dOp>, Vec<Transform2dOp>) = match (
        from.and_then(CascadeTransform::ops),
        to.and_then(CascadeTransform::ops),
    ) {
        (Some(f), Some(t)) if ops_match_variants(f, t) => (f.to_vec(), t.to_vec()),
        (None, Some(t)) if from.is_none() && from_legacy.is_identity() => {
            (t.iter().copied().map(identity_op_for).collect(), t.to_vec())
        }
        (Some(f), None) if to.is_none() && to_legacy.is_identity() => {
            (f.to_vec(), f.iter().copied().map(identity_op_for).collect())
        }
        _ => return None,
    };
    let mut out = Vec::with_capacity(lhs.len());
    for (a, b) in lhs.into_iter().zip(rhs) {
        match (a, b) {
            (Transform2dOp::Translate(fx, fy), Transform2dOp::Translate(tx, ty)) => {
                out.push(Transform2dOp::Translate(
                    lerp_linear_lp(fx, tx, progress)?,
                    lerp_linear_lp(fy, ty, progress)?,
                ));
            }
            (Transform2dOp::Rotate(fd), Transform2dOp::Rotate(td)) => {
                let d = fd.to_f64_deg() + (td.to_f64_deg() - fd.to_f64_deg()) * f64::from(progress);
                out.push(Transform2dOp::Rotate(FixedDeg::from_f64_deg(d)));
            }
            (Transform2dOp::Scale(fsx, fsy), Transform2dOp::Scale(tsx, tsy)) => {
                let sx = fsx.to_f64() + (tsx.to_f64() - fsx.to_f64()) * f64::from(progress);
                let sy = fsy.to_f64() + (tsy.to_f64() - fsy.to_f64()) * f64::from(progress);
                out.push(Transform2dOp::Scale(
                    FixedFactor::from_f64(sx),
                    FixedFactor::from_f64(sy),
                ));
            }
            (Transform2dOp::Skew(fx, fy), Transform2dOp::Skew(tx, ty)) => {
                let dx =
                    fx.to_f64_deg() + (tx.to_f64_deg() - fx.to_f64_deg()) * f64::from(progress);
                let dy =
                    fy.to_f64_deg() + (ty.to_f64_deg() - fy.to_f64_deg()) * f64::from(progress);
                out.push(Transform2dOp::Skew(
                    FixedDeg::from_f64_deg(dx),
                    FixedDeg::from_f64_deg(dy),
                ));
            }
            _ => return None,
        }
    }
    Some(CascadeTransform::new(Arc::from(out.into_boxed_slice())))
}

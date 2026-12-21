//! 场景绘制变换矩阵与级联有序变换管线（插值数学统一由 `zenui_style::cascade::animate` 完成）。

use std::sync::Arc;

use zenui_style::PaintTransform;
use zenui_style::cascade::Transform2dOp;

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

    /// 若矩阵为纯平移（含恒等），返回 `(tx, ty)`；包含缩放/旋转/错切时返回 `None`。
    pub(crate) fn pure_translation(self) -> Option<Point> {
        (self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0)
            .then_some(Point::new(self.tx, self.ty))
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
    pub(crate) fn is_finite(self) -> bool {
        is_finite_matrix(self)
    }

    /// 是否为纯平移（无缩放/旋转/错切）。
    pub(crate) fn is_pure_translation(self) -> bool {
        self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0
    }

    /// 旋转、错切、非单位缩放或亚像素平移所需的世界空间抗锯齿保守外扩（逻辑像素）。
    ///
    /// 整数平移与恒等变换返回 `0.0`，保持轴对齐矩形 damage 紧凑；任意旋转/错切/缩放/亚像素
    /// 变换返回 `1.0`（在 100%–200%+ DPI 下恒覆盖至少 1 物理像素的抗锯齿采样边缘）。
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

/// 保留声明顺序与百分比基数的 CSS 2D 级联变换管线（`[translate?, rotate?, scale?, ...transform]`）。
///
/// 避免在布局前以 `0.0` 解析百分比或把非交换矩阵压扁成标量，也不受 `i16` 缩放截断影响；
/// 过渡与关键帧插值已统一在预布局 `zenui_style::cascade::animate` 中求值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CascadeTransform {
    /// 声明顺序保留的原始变换操作列。
    Ops(Arc<[Transform2dOp]>),
}

impl CascadeTransform {
    pub(crate) fn new(ops: Arc<[Transform2dOp]>) -> Self {
        Self::Ops(ops)
    }

    pub(crate) fn ops(&self) -> Option<&[Transform2dOp]> {
        match self {
            Self::Ops(ops) => Some(ops),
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
        }
    }
}

fn is_finite_matrix(m: PaintMatrix) -> bool {
    m.components().iter().all(|v| v.is_finite())
}

/// 统一 `skew()` 奇异角防护（`±90deg mod 180deg` 或非有限正切安全坍缩为零缩放）。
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

//! Tier-1B 通用混合/凹角/越界虚线环精确切片（零 `ring_clip`、零 `pad`、零 CDT、零 PDE）。
//!
//! 覆盖所有含凹角（`notch` / `scoop` / `superellipse(K < 0)`）或内盒叠角越界（`needs_outer_clip`）的
//! 闭合均匀虚线边框：
//! 1. 局部视口裁剪与原点平移（兼容 `33,554,432 px` 超大盒精度与预算）；
//! 2. 纯直边段 OFF 中点快速切出（`2000:1` 极薄环零膨胀，同时校验邻角与对角安全间隙）；
//! 3. 精确扫描带梯形布尔 $R = \Omega_{\mathrm{out}} \setminus (\Omega_{\mathrm{in}} \cup \text{Cutouts})$
//!    + 水平 Steiner 插点 + Lawson 翻转（支持任意亏格、零孔、多孤岛与内外曲线穿刺）；
//! 4. 越出 $R$ 的中线游离段沿 $\partial R$ 较短弧重路由（循环旋转起点消除首尾错配）；
//! 5. 约化切线/公切线可见图测地场 $\Phi(p) = d_R(p, \gamma_{\mathrm{OFF}}) - d_R(p, \gamma_{\mathrm{ON}})$
//!    （杜绝一切跨窄孔渗色）；
//! 6. 1-不规则红绿（Bank–Sherman–Weiser）协调细化（零 T 形悬挂点）；
//! 7. 规范共享边精确二分求根 + $O(E)$ 半边轮廓缝合，单次 `Fill::NonZero` 绘制。

use std::collections::HashMap;

use vello_common::kurbo::{CubicBez, ParamCurve, Rect as KurboRect};

use super::super::super::shape::CornerRadii;
use super::super::super::superellipse::corner_shape_cubics;
use super::super::monotonic_cubic_interval_1d;

/// Tier-1B 协调细化三角形硬预算上限（防止病态输入导致 CPU/内存 DoS）。
pub(super) const MAX_TIER1B_TRIS: usize = 32_768;

/// 不可达孤岛测地哨兵值。
pub(super) const INF_DIST: f64 = 1e12;

#[derive(Clone, Copy, Debug)]
pub(super) struct Pt2 {
    pub(super) x: f64,
    pub(super) y: f64,
}

impl Pt2 {
    #[inline]
    pub(super) fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    #[inline]
    pub(super) fn dist2(self, o: Self) -> f64 {
        let dx = self.x - o.x;
        let dy = self.y - o.y;
        dx * dx + dy * dy
    }

    #[inline]
    pub(super) fn dist(self, o: Self) -> f64 {
        self.dist2(o).sqrt()
    }

    #[inline]
    pub(super) fn lerp(self, o: Self, t: f64) -> Self {
        Self {
            x: self.x + (o.x - self.x) * t,
            y: self.y + (o.y - self.y) * t,
        }
    }
}

#[inline]
pub(super) fn cross2(a: Pt2, b: Pt2, c: Pt2) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

#[inline]
pub(super) fn corner_radii_pair(c: CornerRadii, k: usize) -> (f64, f64) {
    match k {
        0 => c.tl,
        1 => c.tr,
        2 => c.br,
        _ => c.bl,
    }
}

/// 带预计算包围盒的 2D 有向边（用于边界阻塞检测与中线切分）。
#[derive(Clone, Copy, Debug)]
pub(super) struct Edge2 {
    pub(super) ax: f64,
    pub(super) ay: f64,
    pub(super) dx: f64,
    pub(super) dy: f64,
    pub(super) x0: f64,
    pub(super) x1: f64,
    pub(super) y0: f64,
    pub(super) y1: f64,
}

impl Edge2 {
    #[inline]
    fn new(a: Pt2, b: Pt2) -> Self {
        Self {
            ax: a.x,
            ay: a.y,
            dx: b.x - a.x,
            dy: b.y - a.y,
            x0: a.x.min(b.x),
            x1: a.x.max(b.x),
            y0: a.y.min(b.y),
            y1: a.y.max(b.y),
        }
    }
}

/// 中线活跃/间隙子段（含预计算投影倒数长度平方与包围盒）。
#[derive(Clone, Copy, Debug)]
pub(super) struct MidSeg {
    pub(super) ax: f64,
    pub(super) ay: f64,
    pub(super) bx: f64,
    pub(super) by: f64,
    pub(super) dx: f64,
    pub(super) dy: f64,
    inv_len2: f64,
    pub(super) x0: f64,
    pub(super) x1: f64,
    pub(super) y0: f64,
    pub(super) y1: f64,
    pub(super) is_on: bool,
}

impl MidSeg {
    pub(super) fn new(a: Pt2, b: Pt2, is_on: bool) -> Self {
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let len2 = dx * dx + dy * dy;
        Self {
            ax: a.x,
            ay: a.y,
            bx: b.x,
            by: b.y,
            dx,
            dy,
            inv_len2: if len2 > 1e-24 { 1.0 / len2 } else { 0.0 },
            x0: a.x.min(b.x),
            x1: a.x.max(b.x),
            y0: a.y.min(b.y),
            y1: a.y.max(b.y),
            is_on,
        }
    }

    #[inline]
    pub(super) fn closest_point(&self, p: Pt2) -> (Pt2, f64) {
        let t = if self.inv_len2 > 0.0 {
            (((p.x - self.ax) * self.dx + (p.y - self.ay) * self.dy) * self.inv_len2)
                .clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = Pt2::new(self.ax + self.dx * t, self.ay + self.dy * t);
        (q, p.dist(q))
    }

    #[inline]
    pub(super) fn midpoint(&self) -> Pt2 {
        Pt2::new(0.5 * (self.ax + self.bx), 0.5 * (self.ay + self.by))
    }
}

/// 自适应扁平化单条三次贝塞尔（弦高误差 <= `tol`，每段最多细分 64 步）。
pub(super) fn flatten_cubic(cb: CubicBez, tol: f64, out: &mut Vec<Pt2>) {
    fn rec(cb: CubicBez, tol2: f64, depth: u8, out: &mut Vec<Pt2>) {
        // 用两控制点到弦的垂直距离平方估计最大弦高误差（3/4 系数）。
        let d = cb.p3 - cb.p0;
        let len2 = d.hypot2();
        let flat = if depth >= 6 {
            true
        } else if len2 <= 1e-18 {
            cb.p1
                .distance_squared(cb.p0)
                .max(cb.p2.distance_squared(cb.p0))
                <= tol2
        } else {
            let e1 = (cb.p1 - cb.p0).cross(d);
            let e2 = (cb.p2 - cb.p0).cross(d);
            let max_h2 = (e1 * e1).max(e2 * e2) / len2;
            0.5625 * max_h2 <= tol2
        };
        if flat {
            out.push(Pt2::new(cb.p3.x, cb.p3.y));
        } else {
            let (l, r) = split_cubic(cb, 0.5);
            rec(l, tol2, depth + 1, out);
            rec(r, tol2, depth + 1, out);
        }
    }
    rec(cb, tol * tol, 0, out);
}

#[inline]
fn split_cubic(cb: CubicBez, t: f64) -> (CubicBez, CubicBez) {
    let p01 = cb.p0.lerp(cb.p1, t);
    let p12 = cb.p1.lerp(cb.p2, t);
    let p23 = cb.p2.lerp(cb.p3, t);
    let p012 = p01.lerp(p12, t);
    let p123 = p12.lerp(p23, t);
    let mid = p012.lerp(p123, t);
    (
        CubicBez::new(cb.p0, p01, p012, mid),
        CubicBez::new(mid, p123, p23, cb.p3),
    )
}

#[inline]
fn segment_intersects_rect(a: Pt2, b: Pt2, r: KurboRect) -> bool {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [
        (-dx, a.x - r.x0),
        (dx, r.x1 - a.x),
        (-dy, a.y - r.y0),
        (dy, r.y1 - a.y),
    ] {
        if p.abs() <= 1e-15 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return false;
                }
                t0 = t0.max(t);
            } else {
                if t < t0 {
                    return false;
                }
                t1 = t1.min(t);
            }
        }
    }
    t0 <= t1
}

/// 当曲线本体不与 `vis` 相交但其直弦 `p0 -> p3` 穿过 `vis` 时，二分至每段直弦均严格绕开 `vis`，
/// 防止圆弧/弦弓形切片穿过视口造成内孔假阳性带或吞没视口内有效边框（设叶数与深度双重上限防病态退化）。
fn push_cubic_avoiding_vis(
    cb: CubicBez,
    vis: KurboRect,
    depth: u32,
    leaves: &mut usize,
    dst: &mut Vec<Pt2>,
) {
    let p0 = Pt2::new(cb.p0.x, cb.p0.y);
    let p3 = Pt2::new(cb.p3.x, cb.p3.y);
    if depth >= 24 || *leaves >= 128 || !segment_intersects_rect(p0, p3, vis) {
        *leaves += 1;
        if dst.last().is_none_or(|last| last.dist2(p3) > 1e-14) {
            dst.push(p3);
        }
        return;
    }
    let (l, r) = split_cubic(cb, 0.5);
    push_cubic_avoiding_vis(l, vis, depth + 1, leaves, dst);
    push_cubic_avoiding_vis(r, vis, depth + 1, leaves, dst);
}

/// 将带圆角/超椭圆的矩形按顺时针扁平化为闭合多边形（支持超大盒局部视口裁剪与原点平移）。
pub(super) fn flatten_rounded_rect_poly(
    rect: KurboRect,
    corners: CornerRadii,
    tol: f64,
    vis_clip: Option<KurboRect>,
    origin: Pt2,
) -> Vec<Pt2> {
    if rect.width() <= 1e-12 || rect.height() <= 1e-12 {
        return Vec::new();
    }
    let x0 = rect.x0;
    let y0 = rect.y0;
    let x1 = rect.x1;
    let y1 = rect.y1;
    let r = [corners.tl, corners.tr, corners.br, corners.bl];
    let mut raw: Vec<Pt2> = Vec::with_capacity(96);

    let push_pt = |dst: &mut Vec<Pt2>, p: Pt2| {
        if let Some(&last) = dst.last()
            && last.dist2(p) <= 1e-14
        {
            return;
        }
        dst.push(p);
    };

    let push_cubic_clipped = |dst: &mut Vec<Pt2>, cb: CubicBez| {
        push_pt(dst, Pt2::new(cb.p0.x, cb.p0.y));
        if let Some(vis) = vis_clip {
            let tx =
                monotonic_cubic_interval_1d(cb.p0.x, cb.p1.x, cb.p2.x, cb.p3.x, vis.x0, vis.x1);
            let ty =
                monotonic_cubic_interval_1d(cb.p0.y, cb.p1.y, cb.p2.y, cb.p3.y, vis.y0, vis.y1);
            if let (Some(tx), Some(ty)) = (tx, ty) {
                let t0 = tx.0.max(ty.0);
                let t1 = tx.1.min(ty.1);
                if t1 > t0 + 1e-12 {
                    if t0 > 1e-12 {
                        let p = cb.eval(t0);
                        push_pt(dst, Pt2::new(p.x, p.y));
                    }
                    let sub = cb.subsegment(t0..t1);
                    let mut tmp = Vec::new();
                    flatten_cubic(sub, tol, &mut tmp);
                    for p in tmp {
                        push_pt(dst, p);
                    }
                    if t1 < 1.0 - 1e-12 {
                        push_pt(dst, Pt2::new(cb.p3.x, cb.p3.y));
                    }
                    return;
                }
            }
            let mut leaves = 0usize;
            push_cubic_avoiding_vis(cb, vis, 0, &mut leaves, dst);
        } else {
            let mut tmp = Vec::new();
            flatten_cubic(cb, tol, &mut tmp);
            for p in tmp {
                push_pt(dst, p);
            }
        }
    };

    let emit_corner = |dst: &mut Vec<Pt2>, k: usize| {
        let cbs = corner_shape_cubics(rect, corners, k);
        if cbs.is_empty() {
            let v = match k {
                0 => Pt2::new(x0, y0),
                1 => Pt2::new(x1, y0),
                2 => Pt2::new(x1, y1),
                _ => Pt2::new(x0, y1),
            };
            push_pt(dst, v);
        } else {
            for cb in cbs {
                push_cubic_clipped(dst, cb);
            }
        }
    };

    push_pt(&mut raw, Pt2::new(x0 + r[0].0, y0));
    push_pt(&mut raw, Pt2::new(x1 - r[1].0, y0));
    emit_corner(&mut raw, 1);
    push_pt(&mut raw, Pt2::new(x1, y1 - r[2].1));
    emit_corner(&mut raw, 2);
    push_pt(&mut raw, Pt2::new(x0 + r[3].0, y1));
    emit_corner(&mut raw, 3);
    push_pt(&mut raw, Pt2::new(x0, y0 + r[0].1));
    emit_corner(&mut raw, 0);

    if raw.len() >= 2 && raw[0].dist2(*raw.last().unwrap()) <= 1e-14 {
        raw.pop();
    }
    let clipped = if let Some(vis) = vis_clip {
        clip_poly_rect(&raw, vis)
    } else {
        raw
    };
    clipped
        .into_iter()
        .map(|p| Pt2::new(p.x - origin.x, p.y - origin.y))
        .collect()
}

/// Sutherland-Hodgman 矩形裁剪（保持原始多边形顺时针朝向，零退化重复顶点）。
fn clip_poly_rect(poly: &[Pt2], r: KurboRect) -> Vec<Pt2> {
    if poly.len() < 3 {
        return Vec::new();
    }
    let clip_half = |pts: &[Pt2],
                     inside: &dyn Fn(Pt2) -> bool,
                     intersect: &dyn Fn(Pt2, Pt2) -> Pt2|
     -> Vec<Pt2> {
        let mut out = Vec::with_capacity(pts.len() + 2);
        let n = pts.len();
        if n == 0 {
            return out;
        }
        let mut prev = pts[n - 1];
        let mut prev_in = inside(prev);
        for &cur in pts {
            let cur_in = inside(cur);
            if cur_in != prev_in {
                let ip = intersect(prev, cur);
                if out.last().is_none_or(|p: &Pt2| p.dist2(ip) > 1e-14) {
                    out.push(ip);
                }
            }
            if cur_in && out.last().is_none_or(|p: &Pt2| p.dist2(cur) > 1e-14) {
                out.push(cur);
            }
            prev = cur;
            prev_in = cur_in;
        }
        if out.len() >= 2 && out[0].dist2(*out.last().unwrap()) <= 1e-14 {
            out.pop();
        }
        out
    };

    let p1 = clip_half(poly, &|p| p.x >= r.x0, &|a, b| {
        let t = (r.x0 - a.x) / (b.x - a.x);
        Pt2::new(r.x0, a.y + (b.y - a.y) * t)
    });
    let p2 = clip_half(&p1, &|p| p.x <= r.x1, &|a, b| {
        let t = (r.x1 - a.x) / (b.x - a.x);
        Pt2::new(r.x1, a.y + (b.y - a.y) * t)
    });
    let p3 = clip_half(&p2, &|p| p.y >= r.y0, &|a, b| {
        let t = (r.y0 - a.y) / (b.y - a.y);
        Pt2::new(a.x + (b.x - a.x) * t, r.y0)
    });
    clip_half(&p3, &|p| p.y <= r.y1, &|a, b| {
        let t = (r.y1 - a.y) / (b.y - a.y);
        Pt2::new(a.x + (b.x - a.x) * t, r.y1)
    })
}

/// 扫描带内单个水平梯形（`y ∈ [y0, y1]`，底边 `[xl0, xr0]`，顶边 `[xl1, xr1]`）。
#[derive(Clone, Copy, Debug)]
struct SlabTrap {
    xl0: f64,
    xr0: f64,
    xl1: f64,
    xr1: f64,
}

struct SlabBand {
    y0: f64,
    y1: f64,
    traps: Vec<SlabTrap>,
}

/// 精确扫描带布尔环带 $R = \Omega_{\mathrm{out}} \setminus (\Omega_{\mathrm{in}} \cup \text{Cutouts})$。
pub(super) struct SlabRing {
    bands: Vec<SlabBand>,
    pub(super) verts: Vec<Pt2>,
    pub(super) tris: Vec<[usize; 3]>,
    pub(super) boundary_edges: Vec<Edge2>,
    pub(super) boundary_loops: Vec<Vec<Pt2>>,
    pub(super) reflex_nodes: Vec<ReflexNode>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ReflexNode {
    pub(super) p: Pt2,
    pub(super) prev: Pt2,
    pub(super) next: Pt2,
    pub(super) dist_on: f64,
    pub(super) dist_off: f64,
}

/// 扫描带布尔多边形边（含归属标记：`is_outer` 与方向 `dir`）。
#[derive(Clone, Copy)]
struct PolyEdge {
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    y_lo: f64,
    y_hi: f64,
    is_outer: bool,
    dir: i32,
}

impl PolyEdge {
    #[inline]
    fn x_at(&self, y: f64) -> f64 {
        let t = (y - self.ay) / (self.by - self.ay);
        self.ax + (self.bx - self.ax) * t
    }
}

/// 计算两条非水平线段的包含端点交点 `y`（`t, u ∈ [-1e-9, 1 + 1e-9]`，防近端点蝴蝶结梯形）。
#[inline]
fn seg_crossing_y_inclusive(a: &PolyEdge, b: &PolyEdge) -> Option<f64> {
    if a.y_hi < b.y_lo - 1e-11 || b.y_hi < a.y_lo - 1e-11 {
        return None;
    }
    let ax_min = a.ax.min(a.bx);
    let ax_max = a.ax.max(a.bx);
    let bx_min = b.ax.min(b.bx);
    let bx_max = b.ax.max(b.bx);
    if ax_max < bx_min - 1e-11 || bx_max < ax_min - 1e-11 {
        return None;
    }
    let dax = a.bx - a.ax;
    let day = a.by - a.ay;
    let dbx = b.bx - b.ax;
    let dby = b.by - b.ay;
    let den = dax * dby - day * dbx;
    let scale = (dax * dax + day * day).sqrt() * (dbx * dbx + dby * dby).sqrt();
    if den.abs() <= 1e-12 * scale.max(1.0) {
        return None;
    }
    let rx = b.ax - a.ax;
    let ry = b.ay - a.ay;
    let t = (rx * dby - ry * dbx) / den;
    let u = (rx * day - ry * dax) / den;
    if (-1e-9..=1.0 + 1e-9).contains(&t) && (-1e-9..=1.0 + 1e-9).contains(&u) {
        let tc = t.clamp(0.0, 1.0);
        Some(a.ay + day * tc)
    } else {
        None
    }
}

/// 空间哈希顶点去重表（公差 `1e-6`）。
struct VertWeld {
    verts: Vec<Pt2>,
    grid: HashMap<(i64, i64), Vec<usize>>,
}

impl VertWeld {
    fn new(cap: usize) -> Self {
        Self {
            verts: Vec::with_capacity(cap),
            grid: HashMap::with_capacity(cap),
        }
    }

    fn add(&mut self, p: Pt2) -> usize {
        const CELL: f64 = 1e-4;
        const TOL2: f64 = 1e-12;
        let gx = (p.x / CELL).floor() as i64;
        let gy = (p.y / CELL).floor() as i64;
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(bucket) = self.grid.get(&(gx + dx, gy + dy)) {
                    for &id in bucket {
                        if self.verts[id].dist2(p) <= TOL2 {
                            return id;
                        }
                    }
                }
            }
        }
        let id = self.verts.len();
        self.verts.push(p);
        self.grid.entry((gx, gy)).or_default().push(id);
        id
    }
}

/// `SlabRing::build` 的三态结果：严格区分真正空环带（如视口完全落于内孔或被直边切出清空）
/// 与超三角形预算截断，防止空视口误落入外裁剪占空比兜底。
pub(super) enum SlabBuildResult {
    Built(SlabRing),
    Empty,
    OverBudget,
}

impl SlabRing {
    /// 构造精确布尔环带 $R = \Omega_{\mathrm{out}} \setminus (\bigcup \text{holes})$，
    /// 执行水平 Steiner 插点、短对角三角剖分、Lawson 翻转与边界/凹点提取。
    pub(super) fn build(outer: &[Pt2], holes: &[Vec<Pt2>], w: f64) -> SlabBuildResult {
        let mut edges: Vec<PolyEdge> = Vec::with_capacity(outer.len() + 64);
        let mut ys: Vec<f64> = Vec::with_capacity(outer.len() + 64);

        let mut push_poly = |pts: &[Pt2], is_outer: bool| {
            let n = pts.len();
            if n < 3 {
                return;
            }
            for i in 0..n {
                let a = pts[i];
                let b = pts[(i + 1) % n];
                ys.push(a.y);
                let dy = b.y - a.y;
                if dy.abs() <= 1e-12 {
                    continue;
                }
                edges.push(PolyEdge {
                    ax: a.x,
                    ay: a.y,
                    bx: b.x,
                    by: b.y,
                    y_lo: a.y.min(b.y),
                    y_hi: a.y.max(b.y),
                    is_outer,
                    dir: if dy > 0.0 { 1 } else { -1 },
                });
            }
        };

        push_poly(outer, true);
        for h in holes {
            push_poly(h, false);
        }
        if edges.is_empty() {
            return SlabBuildResult::Empty;
        }

        // 收集全对含端点交点 y 值，防止近端点交叉形成蝴蝶结梯形。
        let ne = edges.len();
        for i in 0..ne {
            for j in (i + 1)..ne {
                if let Some(yc) = seg_crossing_y_inclusive(&edges[i], &edges[j]) {
                    ys.push(yc);
                }
            }
        }
        crate::sort_util::sort_f64s(&mut ys);
        ys.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
        if ys.len() < 2 {
            return SlabBuildResult::Empty;
        }

        // 逐扫描带求解活跃交点，并内检带内换序以消除任何残余带内交错。
        let mut bands: Vec<SlabBand> = Vec::with_capacity(ys.len());
        let mut slab_stack: Vec<(f64, f64, u8)> = Vec::with_capacity(ys.len());
        for win in ys.windows(2).rev() {
            if win[1] - win[0] > 1e-9 {
                slab_stack.push((win[0], win[1], 0));
            }
        }

        #[derive(Clone, Copy)]
        struct ActiveHit {
            x0: f64,
            x1: f64,
            xm: f64,
            is_outer: bool,
            dir: i32,
        }

        let mut active: Vec<ActiveHit> = Vec::with_capacity(32);
        while let Some((y0, y1, depth)) = slab_stack.pop() {
            let ym = 0.5 * (y0 + y1);
            active.clear();
            for e in &edges {
                if e.y_lo <= ym && e.y_hi > ym {
                    let x0 = e.x_at(y0);
                    let x1 = e.x_at(y1);
                    active.push(ActiveHit {
                        x0,
                        x1,
                        xm: 0.5 * (x0 + x1),
                        is_outer: e.is_outer,
                        dir: e.dir,
                    });
                }
            }
            if active.len() < 2 {
                continue;
            }
            active.sort_by(|a, b| {
                a.xm.total_cmp(&b.xm)
                    .then_with(|| a.x0.total_cmp(&b.x0))
                    .then_with(|| a.x1.total_cmp(&b.x1))
            });
            // 带内换序检测：若相邻边在带顶与带底反转，则精确二分该带。
            if depth < 8 {
                let mut split_y = None;
                for pair in active.windows(2) {
                    let a = pair[0];
                    let b = pair[1];
                    let d0 = a.x0 - b.x0;
                    let d1 = a.x1 - b.x1;
                    if (d0 > 1e-10 && d1 < -1e-10) || (d0 < -1e-10 && d1 > 1e-10) {
                        let t = (d0 / (d0 - d1)).clamp(0.05, 0.95);
                        let yc = y0 + (y1 - y0) * t;
                        if yc > y0 + 1e-10 && yc < y1 - 1e-10 {
                            split_y = Some(yc);
                            break;
                        }
                    }
                }
                if let Some(yc) = split_y {
                    slab_stack.push((yc, y1, depth + 1));
                    slab_stack.push((y0, yc, depth + 1));
                    continue;
                }
            }

            let mut wo = 0i32;
            let mut wi = 0i32;
            let mut traps: Vec<SlabTrap> = Vec::new();
            for i in 0..(active.len() - 1) {
                if active[i].is_outer {
                    wo += active[i].dir;
                } else {
                    wi += active[i].dir;
                }
                if wo != 0 && wi == 0 {
                    let xl0 = active[i].x0;
                    let xr0 = active[i + 1].x0;
                    let xl1 = active[i].x1;
                    let xr1 = active[i + 1].x1;
                    if (xr0 - xl0) > 1e-10 || (xr1 - xl1) > 1e-10 {
                        // 合并同带紧邻贴合梯形避免冗余内边。
                        if let Some(prev) = traps.last_mut()
                            && (prev.xr0 - xl0).abs() <= 1e-9
                            && (prev.xr1 - xl1).abs() <= 1e-9
                        {
                            prev.xr0 = xr0;
                            prev.xr1 = xr1;
                        } else {
                            traps.push(SlabTrap {
                                xl0,
                                xr0: xr0.max(xl0),
                                xl1,
                                xr1: xr1.max(xl1),
                            });
                        }
                    }
                }
            }
            if !traps.is_empty() {
                bands.push(SlabBand { y0, y1, traps });
            }
        }
        if bands.is_empty() {
            return SlabBuildResult::Empty;
        }

        // 收集所有带界水平线上的横坐标与水平 Steiner 插点（间距 <= 0.8w），保证相邻扫描带共顶点零 T 节点。
        let max_dx = (0.8 * w).max(4.0);
        let mut line_xs: HashMap<i64, Vec<f64>> = HashMap::with_capacity(bands.len() * 2);
        let y_key = |y: f64| -> i64 { (y * 1e7).round() as i64 };
        let mut add_span_xs = |y: f64, xa: f64, xb: f64| {
            let entry = line_xs.entry(y_key(y)).or_default();
            entry.push(xa);
            entry.push(xb);
            let span = xb - xa;
            if span > max_dx {
                let n = (span / max_dx).ceil().min(256.0) as usize;
                for k in 1..n {
                    entry.push(xa + span * (k as f64) / (n as f64));
                }
            }
        };
        for b in &bands {
            for t in &b.traps {
                add_span_xs(b.y0, t.xl0, t.xr0);
                add_span_xs(b.y1, t.xl1, t.xr1);
            }
        }
        for xs in line_xs.values_mut() {
            crate::sort_util::sort_f64s(xs);
            xs.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);
        }

        // 为每个梯形构造上下顶点链并执行协调三角剖分（短对角优先）。
        let mut weld = VertWeld::new(bands.len() * 4);
        let mut tris: Vec<[usize; 3]> = Vec::with_capacity(bands.len() * 4);
        let mut top_ids: Vec<usize> = Vec::new();
        let mut bot_ids: Vec<usize> = Vec::new();

        for b in &bands {
            let xs0 = &line_xs[&y_key(b.y0)];
            let xs1 = &line_xs[&y_key(b.y1)];
            for t in &b.traps {
                top_ids.clear();
                bot_ids.clear();
                let gather = |xs: &[f64],
                              lo: f64,
                              hi: f64,
                              y: f64,
                              dst: &mut Vec<usize>,
                              weld: &mut VertWeld| {
                    dst.push(weld.add(Pt2::new(lo, y)));
                    let start = xs.partition_point(|&v| v <= lo + 1e-6);
                    for &v in &xs[start..] {
                        if v >= hi - 1e-6 {
                            break;
                        }
                        let id = weld.add(Pt2::new(v, y));
                        if dst.last().copied() != Some(id) {
                            dst.push(id);
                        }
                    }
                    let end_id = weld.add(Pt2::new(hi, y));
                    if dst.last().copied() != Some(end_id) {
                        dst.push(end_id);
                    }
                };
                gather(xs0, t.xl0, t.xr0, b.y0, &mut top_ids, &mut weld);
                gather(xs1, t.xl1, t.xr1, b.y1, &mut bot_ids, &mut weld);

                // 双指针贪心短对角剖分带状梯形（保持 CW 正面积 `cross2 > 1e-11`）。
                let mut i = 0usize;
                let mut j = 0usize;
                while i + 1 < top_ids.len() || j + 1 < bot_ids.len() {
                    let choose_top = if i + 1 >= top_ids.len() {
                        false
                    } else if j + 1 >= bot_ids.len() {
                        true
                    } else {
                        let d_top = weld.verts[top_ids[i + 1]].dist2(weld.verts[bot_ids[j]]);
                        let d_bot = weld.verts[top_ids[i]].dist2(weld.verts[bot_ids[j + 1]]);
                        d_top <= d_bot
                    };
                    let tri = if choose_top {
                        let tr = [top_ids[i], top_ids[i + 1], bot_ids[j]];
                        i += 1;
                        tr
                    } else {
                        let tr = [top_ids[i], bot_ids[j + 1], bot_ids[j]];
                        j += 1;
                        tr
                    };
                    if tri[0] != tri[1]
                        && tri[1] != tri[2]
                        && tri[2] != tri[0]
                        && cross2(weld.verts[tri[0]], weld.verts[tri[1]], weld.verts[tri[2]])
                            > 1e-11
                    {
                        tris.push(tri);
                    }
                    if tris.len() > MAX_TIER1B_TRIS {
                        return SlabBuildResult::OverBudget;
                    }
                }
            }
        }
        if tris.is_empty() {
            return SlabBuildResult::Empty;
        }

        let verts = weld.verts;
        lawson_flip(&verts, &mut tris, 5);

        // 提取精确有向边界半边（出现恰好一次的无向边），串接成闭合边界环并提取凹顶点。
        let (boundary_edges, boundary_loops, reflex_nodes) =
            extract_boundary_and_reflex(&verts, &tris);
        if boundary_edges.is_empty() {
            return SlabBuildResult::Empty;
        }

        SlabBuildResult::Built(Self {
            bands,
            verts,
            tris,
            boundary_edges,
            boundary_loops,
            reflex_nodes,
        })
    }

    /// $O(\log S)$ 精确判定点 `p` 是否落于布尔环带 $R$ 内部或边界。
    pub(super) fn in_r(&self, p: Pt2) -> bool {
        let idx = self.bands.partition_point(|b| b.y1 < p.y - 1e-9);
        for bi in idx..self.bands.len() {
            let b = &self.bands[bi];
            if b.y0 > p.y + 1e-9 {
                break;
            }
            let h = b.y1 - b.y0;
            let t = if h > 1e-12 {
                ((p.y - b.y0) / h).clamp(0.0, 1.0)
            } else {
                0.5
            };
            for tr in &b.traps {
                let xl = tr.xl0 + (tr.xl1 - tr.xl0) * t;
                let xr = tr.xr0 + (tr.xr1 - tr.xr0) * t;
                if p.x >= xl - 1e-8 && p.x <= xr + 1e-8 {
                    return true;
                }
            }
        }
        false
    }

    /// 判定线段 `p -> q` 是否完全位于环带 $R$ 内（可见性检测，含近距与端点防自阻塞守卫）。
    pub(super) fn vis(&self, p: Pt2, q: Pt2) -> bool {
        let dx = q.x - p.x;
        let dy = q.y - p.y;
        let len2 = dx * dx + dy * dy;
        if len2 <= 1e-8 {
            return true;
        }
        // 1/4、1/2、3/4 采样快速过滤穿孔直线。
        if !self.in_r(Pt2::new(p.x + 0.5 * dx, p.y + 0.5 * dy))
            || !self.in_r(Pt2::new(p.x + 0.25 * dx, p.y + 0.25 * dy))
            || !self.in_r(Pt2::new(p.x + 0.75 * dx, p.y + 0.75 * dy))
        {
            return false;
        }
        let len = len2.sqrt();
        let tmin = (1e-4 / len).min(0.1);
        let tmax = 1.0 - tmin;
        let x0 = p.x.min(q.x);
        let x1 = p.x.max(q.x);
        let y0 = p.y.min(q.y);
        let y1 = p.y.max(q.y);

        for e in &self.boundary_edges {
            if e.x1 < x0 - 1e-9 || e.x0 > x1 + 1e-9 || e.y1 < y0 - 1e-9 || e.y0 > y1 + 1e-9 {
                continue;
            }
            let den = dx * e.dy - dy * e.dx;
            if den.abs() <= 1e-13 * len {
                continue;
            }
            let rx = e.ax - p.x;
            let ry = e.ay - p.y;
            let t = (rx * e.dy - ry * e.dx) / den;
            if t <= tmin || t >= tmax {
                continue;
            }
            let u = (rx * dy - ry * dx) / den;
            if (-1e-9..=1.0 + 1e-9).contains(&u) {
                return false;
            }
        }
        true
    }
}

/// 最多 `max_passes` 轮内部边 Delaunay Lawson 翻转（改善扁平带状三角形质量）。
fn lawson_flip(verts: &[Pt2], tris: &mut [[usize; 3]], max_passes: usize) {
    let mut edge_map: HashMap<(usize, usize), (usize, usize)> =
        HashMap::with_capacity(tris.len() * 3);
    for _ in 0..max_passes {
        edge_map.clear();
        for (ti, tri) in tris.iter().enumerate() {
            for k in 0..3 {
                edge_map.insert((tri[k], tri[(k + 1) % 3]), (ti, tri[(k + 2) % 3]));
            }
        }
        let mut flipped = false;
        let mut locked = vec![false; tris.len()];
        for ti in 0..tris.len() {
            if locked[ti] {
                continue;
            }
            let tri = tris[ti];
            for k in 0..3 {
                let u = tri[k];
                let v = tri[(k + 1) % 3];
                let c = tri[(k + 2) % 3];
                let Some(&(tj, d)) = edge_map.get(&(v, u)) else {
                    continue;
                };
                if tj <= ti || locked[tj] || d == c {
                    continue;
                }
                let pu = verts[u];
                let pv = verts[v];
                let pc = verts[c];
                let pd = verts[d];
                // 严格凸四边形校验（两条新三角形面积均 > 1e-9）且新对角线更短或满足外接圆检验。
                let a1 = cross2(pc, pd, pv);
                let a2 = cross2(pd, pc, pu);
                if a1 <= 1e-9 || a2 <= 1e-9 {
                    continue;
                }
                if in_circumcircle_cw(pu, pv, pc, pd) {
                    tris[ti] = [c, d, v];
                    tris[tj] = [d, c, u];
                    locked[ti] = true;
                    locked[tj] = true;
                    flipped = true;
                    break;
                }
            }
        }
        if !flipped {
            break;
        }
    }
}

/// Y 轴向下屏幕坐标系中，判断 `d` 是否严格落于顺时针三角形 `(a, b, c)` 外接圆内。
#[inline]
fn in_circumcircle_cw(a: Pt2, b: Pt2, c: Pt2, d: Pt2) -> bool {
    let ax = a.x - d.x;
    let ay = a.y - d.y;
    let bx = b.x - d.x;
    let by = b.y - d.y;
    let cx = c.x - d.x;
    let cy = c.y - d.y;
    let det = (ax * ax + ay * ay) * (bx * cy - by * cx) - (bx * bx + by * by) * (ax * cy - ay * cx)
        + (cx * cx + cy * cy) * (ax * by - ay * bx);
    det > 1e-10
}

/// 从三角网提取精确有向边界半边、闭合边界环与全部凹顶点（$R$ 内部角 $> 180^\circ$）。
fn extract_boundary_and_reflex(
    verts: &[Pt2],
    tris: &[[usize; 3]],
) -> (Vec<Edge2>, Vec<Vec<Pt2>>, Vec<ReflexNode>) {
    let mut he_counts: HashMap<(usize, usize), i32> = HashMap::with_capacity(tris.len() * 3);
    for tri in tris {
        for k in 0..3 {
            let u = tri[k];
            let v = tri[(k + 1) % 3];
            if let Some(cnt) = he_counts.get_mut(&(v, u))
                && *cnt > 0
            {
                *cnt -= 1;
                continue;
            }
            *he_counts.entry((u, v)).or_insert(0) += 1;
        }
    }

    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut boundary_edges = Vec::new();
    for (&(u, v), &cnt) in &he_counts {
        if cnt > 0 {
            for _ in 0..cnt {
                adj.entry(u).or_default().push(v);
                boundary_edges.push(Edge2::new(verts[u], verts[v]));
            }
        }
    }

    let loops_ids = stitch_half_edge_loops(verts, &mut adj);
    let mut boundary_loops = Vec::with_capacity(loops_ids.len());
    let mut reflex_nodes = Vec::new();
    for lp in loops_ids {
        let n = lp.len();
        if n < 3 {
            continue;
        }
        let pts: Vec<Pt2> = lp.iter().map(|&id| verts[id]).collect();
        for i in 0..n {
            let prev = pts[(i + n - 1) % n];
            let cur = pts[i];
            let next = pts[(i + 1) % n];
            // Y 向下屏幕坐标下，CW 环内角 > 180°（凹点，含内孔凸角）等价于 `cross2(prev, cur, next) < -1e-9`。
            let l1 = cur.dist(prev);
            let l2 = next.dist(cur);
            if l1 > 1e-9 && l2 > 1e-9 && cross2(prev, cur, next) < -1e-8 * l1 * l2 {
                reflex_nodes.push(ReflexNode {
                    p: cur,
                    prev,
                    next,
                    dist_on: INF_DIST,
                    dist_off: INF_DIST,
                });
            }
        }
        boundary_loops.push(pts);
    }

    (boundary_edges, boundary_loops, reflex_nodes)
}

/// $O(E)$ 半边轮廓缝合：在度 4 切点选择最小逆时针转向，确保环间零交叉与零自交。
pub(super) fn stitch_half_edge_loops(
    verts: &[Pt2],
    adj: &mut HashMap<usize, Vec<usize>>,
) -> Vec<Vec<usize>> {
    let mut loops = Vec::new();
    let keys: Vec<usize> = adj.keys().copied().collect();
    for start_u in keys {
        while let Some(next_v) = adj.get_mut(&start_u).and_then(Vec::pop) {
            let mut chain = vec![start_u];
            let mut prev = start_u;
            let mut cur = next_v;
            let mut guard = 0usize;
            while cur != start_u && guard < 100_000 {
                guard += 1;
                chain.push(cur);
                let Some(cands) = adj.get_mut(&cur) else {
                    break;
                };
                if cands.is_empty() {
                    break;
                }
                let pick_idx = if cands.len() == 1 {
                    0
                } else {
                    let p_prev = verts[prev];
                    let p_cur = verts[cur];
                    let in_ang = (p_prev.y - p_cur.y).atan2(p_prev.x - p_cur.x);
                    let mut best_i = 0usize;
                    let mut best_ang = f64::INFINITY;
                    for (ci, &cand) in cands.iter().enumerate() {
                        let p_n = verts[cand];
                        let out_ang = (p_n.y - p_cur.y).atan2(p_n.x - p_cur.x);
                        // Y 向下屏幕坐标下，最小 `in_ang - out_ang` 对应最紧贴右侧内部 $R$ 的转向，可将 8 字切点拆分为简单无交叉环。
                        let mut diff = in_ang - out_ang;
                        while diff <= 0.0 {
                            diff += std::f64::consts::TAU;
                        }
                        if diff < best_ang {
                            best_ang = diff;
                            best_i = ci;
                        }
                    }
                    best_i
                };
                let nxt = cands.swap_remove(pick_idx);
                prev = cur;
                cur = nxt;
            }
            if chain.len() >= 3 {
                loops.push(chain);
            }
        }
    }
    loops
}

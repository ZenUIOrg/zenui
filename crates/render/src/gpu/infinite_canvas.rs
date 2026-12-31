//! A-Tier GPU-Driven 100,000+ 节点无限画布引擎与确定性语义 Oracle（`#![forbid(unsafe_code)]`）。
//!
//! 关键不变量：
//! - 节点在上传时按 `(z_rank, id)` 升序固定排序，使 GPU 存储槽下标 `0..N` 严格等价于绘制 Z-order；
//! - 计算通道（`canvas_cull.wgsl`）执行视锥与尺寸门槛剔除并直接写出 144 字节 `QuadInstance`（与 `sdf_quad.wgsl`
//!   的 `QuadVsIn` 逐字节同构），热路径单 `CommandRecorder` 经状态屏障后直接绑定为实例化顶点缓冲绘制，零 CPU 回读；
//! - [`SpatialChunkGrid`] 提供 `O(1)` 块查找与局部候选命中，并与全量暴力语义 Oracle（[`InfiniteCanvasScene::hit_test_oracle`]）
//!   在任意平移、缩放、细节门槛与圆角几何下保持 0 偏差；
//! - 全部 GPU 缓冲、绑定组、布局与管线在 `Drop` 时完整释放，严格满足 `LiveResourceCounts::ZERO` 零泄漏契约。

use std::collections::HashMap;

use zenui_gpu::GpuError;

mod engine;
#[cfg(test)]
mod tests;

use super::sdf_pipeline::{QUAD_STRIDE, rgba_to_target_f32};
pub use engine::InfiniteCanvasGpuEngine;

/// 无限画布单次 1D 计算派发支持的最大节点数（`65_535 * 64 = 4_194_240`）。
pub const MAX_CANVAS_NODES: usize = 65_535 * 64;

/// 单个 `GpuCanvasNode` 打包字节长度（32 B）。
pub const GPU_CANVAS_NODE_STRIDE: u64 = 32;

/// 计算剔除工作组大小（与 `canvas_cull.wgsl` `@workgroup_size(64, 1, 1)` 严格一致）。
pub(super) const CULL_WORKGROUP_SIZE: u32 = 64;

/// `CanvasCullUniform` 字节长度（3 × `vec4` = 48 B，D3D12 CBV 自动对齐到 256 B）。
pub(super) const CULL_UNIFORM_SIZE: u64 = 48;

/// 圆形 `p = 2.0` 的 4.12 定点双角打包值（与 `sdf_common.wgsl::unpack_corner_p` 同源）。
const PACKED_ROUND_CORNER_P: u32 = 0x2000_2000;

/// 无限画布中的单个轴对齐圆角矩形节点（世界坐标，单位为逻辑像素）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InfiniteCanvasNode {
    /// 稳定节点唯一标识（同 `z_rank` 时用于确定性次序决胜与命中返回）。
    pub id: u64,
    /// 世界空间左上角 X。
    pub x: f32,
    /// 世界空间左上角 Y。
    pub y: f32,
    /// 世界空间宽度（须 `> 0.0`）。
    pub width: f32,
    /// 世界空间高度（须 `> 0.0`）。
    pub height: f32,
    /// 世界空间圆角半径（`>= 0.0`，渲染与命中时按 `0.5 * min(w_phys, h_phys)` 夹紧）。
    pub corner_radius: f32,
    /// 8-bit 直通 sRGB RGBA 颜色。
    pub color: [u8; 4],
    /// 确定性绘制与命中 Z-order 排序秩（越大越靠前）。
    pub z_rank: u32,
    /// 是否启用可见性（`false` 时参与数据存储但在剔除与命中中被跳过）。
    pub enabled: bool,
}

impl InfiniteCanvasNode {
    /// 将直通 RGBA8 打包为小端 `u32`（与 `canvas_cull.wgsl` 解包一致）。
    #[must_use]
    pub const fn packed_rgba(self) -> u32 {
        (self.color[0] as u32)
            | ((self.color[1] as u32) << 8)
            | ((self.color[2] as u32) << 16)
            | ((self.color[3] as u32) << 24)
    }

    /// 节点几何是否全有限且正面积（非有限输入在 CPU Oracle 与 GPU 上传处统一视为禁用）。
    #[must_use]
    pub fn has_finite_geometry(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
    }

    /// 归一化世界坐标圆角半径（非有限或负值归零）。
    #[must_use]
    pub fn sanitized_corner_radius(self) -> f32 {
        if self.corner_radius.is_finite() && self.corner_radius > 0.0 {
            self.corner_radius
        } else {
            0.0
        }
    }

    fn pack_into(self, out: &mut Vec<u8>) {
        let valid = self.enabled && self.has_finite_geometry();
        let (x, y, w, h, r) = if valid {
            (
                self.x,
                self.y,
                self.width,
                self.height,
                self.sanitized_corner_radius(),
            )
        } else {
            (0.0, 0.0, 0.0, 0.0, 0.0)
        };
        out.extend_from_slice(&x.to_le_bytes());
        out.extend_from_slice(&y.to_le_bytes());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
        out.extend_from_slice(&self.packed_rgba().to_le_bytes());
        out.extend_from_slice(&self.z_rank.to_le_bytes());
        let flags = u32::from(valid);
        out.extend_from_slice(&flags.to_le_bytes());
    }
}

/// 无限画布相机参数（世界坐标到物理像素的仿射缩放平移）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InfiniteCanvasCamera {
    /// 视口左上角对应的世界空间 X 坐标。
    pub origin_x: f32,
    /// 视口左上角对应的世界空间 Y 坐标。
    pub origin_y: f32,
    /// 画布缩放倍率（`> 0.0`）。
    pub zoom: f32,
    /// 设备像素比（`> 0.0`）。
    pub dpr: f32,
    /// 目标视口物理宽度（像素）。
    pub viewport_phys_width: u32,
    /// 目标视口物理高度（像素）。
    pub viewport_phys_height: u32,
    /// 细节剔除最小物理像素门槛（物理宽或高 `< min_size_phys_px` 的节点被剔除）。
    pub min_size_phys_px: f32,
}

impl InfiniteCanvasCamera {
    /// 校验相机参数是否有效并返回综合缩放因子 `scale_phys = zoom * dpr`。
    pub fn validate(&self) -> Result<f32, GpuError> {
        if self.viewport_phys_width == 0 || self.viewport_phys_height == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("infinite canvas viewport dimensions must be > 0"),
            });
        }
        if !self.origin_x.is_finite()
            || !self.origin_y.is_finite()
            || !self.zoom.is_finite()
            || !self.dpr.is_finite()
            || !self.min_size_phys_px.is_finite()
            || self.zoom <= 0.0
            || self.dpr <= 0.0
            || self.min_size_phys_px < 0.0
        {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "infinite canvas camera contains non-finite or non-positive scale",
                ),
            });
        }
        let scale = self.zoom * self.dpr;
        if !scale.is_finite() || scale <= 0.0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("infinite canvas scale_phys overflow or non-positive"),
            });
        }
        Ok(scale)
    }

    /// 物理像素坐标反投影到世界坐标；当 `zoom * dpr` 非有限或 `<= 0.0` 时返回 `(NaN, NaN)`。
    #[must_use]
    pub fn screen_to_world(&self, px_x: f32, px_y: f32) -> (f32, f32) {
        let scale = self.zoom * self.dpr;
        if !scale.is_finite() || scale <= 0.0 {
            return (f32::NAN, f32::NAN);
        }
        (self.origin_x + px_x / scale, self.origin_y + px_y / scale)
    }

    /// 返回当前相机对应的 48 字节 `CanvasCullUniform` 字节流。
    pub(super) fn pack_cull_uniform(
        &self,
        node_count: u32,
        is_linear_fp16: bool,
    ) -> [u8; CULL_UNIFORM_SIZE as usize] {
        let mut out = [0u8; CULL_UNIFORM_SIZE as usize];
        let scale = self.zoom * self.dpr;
        let f0 = [self.origin_x, self.origin_y, scale, self.min_size_phys_px];
        let f1 = [
            self.viewport_phys_width as f32,
            self.viewport_phys_height as f32,
            0.0,
            0.0,
        ];
        let u2 = [node_count, u32::from(is_linear_fp16), 0u32, 0u32];
        for (i, v) in f0.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, v) in f1.iter().enumerate() {
            out[16 + i * 4..16 + (i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, v) in u2.iter().enumerate() {
            out[32 + i * 4..32 + (i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        out
    }
}

/// 确定性世界空间分块哈希索引，支撑 100,000+ 节点下的 `O(1)` 块级命中测试与局部视锥候选查询。
///
/// 跨越超过 `16×16` 块的超大画板节点收入 `oversized_nodes` 并在命中时与局部块候选按 Z-order 归并，
/// 既防止超大节点导致分块索引内存爆炸，又保证与全量暴力 Oracle 严格 0 偏差。
#[derive(Clone, Debug)]
pub struct SpatialChunkGrid {
    chunk_size: f32,
    chunks: HashMap<(i32, i32), Vec<usize>>,
    oversized_nodes: Vec<usize>,
}

impl SpatialChunkGrid {
    /// 按给定世界坐标块边长构建分块空间索引；节点下标列表保持与输入相同的递增 Z-order。
    #[must_use]
    pub fn build(nodes: &[InfiniteCanvasNode], chunk_size: f32) -> Self {
        let chunk_size = if chunk_size.is_finite() && chunk_size > 1.0 {
            chunk_size
        } else {
            512.0
        };
        let mut chunks: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        let mut oversized_nodes = Vec::new();
        for (idx, n) in nodes.iter().enumerate() {
            if !n.enabled || !n.has_finite_geometry() {
                continue;
            }
            let fx0 = (n.x / chunk_size).floor();
            let fy0 = (n.y / chunk_size).floor();
            let fx1 = ((n.x + n.width) / chunk_size).floor();
            let fy1 = ((n.y + n.height) / chunk_size).floor();
            let span_ok = fx0.is_finite()
                && fy0.is_finite()
                && fx1.is_finite()
                && fy1.is_finite()
                && fx0 >= (i32::MIN as f32)
                && fx1 < (i32::MAX as f32)
                && fy0 >= (i32::MIN as f32)
                && fy1 < (i32::MAX as f32)
                && (fx1 - fx0) <= 15.0
                && (fy1 - fy0) <= 15.0;
            if !span_ok {
                oversized_nodes.push(idx);
                continue;
            }
            let cx0 = fx0 as i32;
            let cy0 = fy0 as i32;
            let cx1 = fx1 as i32;
            let cy1 = fy1 as i32;
            for cy in cy0..=cy1 {
                for cx in cx0..=cx1 {
                    chunks.entry((cx, cy)).or_default().push(idx);
                }
            }
        }
        Self {
            chunk_size,
            chunks,
            oversized_nodes,
        }
    }

    /// 索引中当前非空块总数。
    #[must_use]
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// 跨越超限块数的超大画板节点下标切片（按 Z-order 升序排列）。
    #[must_use]
    pub fn oversized_nodes(&self) -> &[usize] {
        &self.oversized_nodes
    }

    /// 查询包含世界坐标 `(wx, wy)` 的块内候选节点下标切片（已按 Z-order 升序排列）。
    #[must_use]
    pub fn candidates_at_world(&self, wx: f32, wy: f32) -> &[usize] {
        if !wx.is_finite() || !wy.is_finite() {
            return &[];
        }
        let fx = (wx / self.chunk_size).floor();
        let fy = (wy / self.chunk_size).floor();
        if !fx.is_finite()
            || !fy.is_finite()
            || fx < (i32::MIN as f32)
            || fx >= (i32::MAX as f32)
            || fy < (i32::MIN as f32)
            || fy >= (i32::MAX as f32)
        {
            return &[];
        }
        let cx = fx as i32;
        let cy = fy as i32;
        self.chunks.get(&(cx, cy)).map_or(&[], Vec::as_slice)
    }
}

/// CPU 语义 Oracle 剔除与几何投影产出（与 `canvas_cull.wgsl` 严格同源）。
#[derive(Clone, Debug)]
pub struct CanvasCpuOracleResult {
    /// 与输入排序节点一一对应的可见性标志（`1` 可见，`0` 被剔除）。
    pub vis_flags: Vec<u32>,
    /// 所有通过视锥与尺寸门槛剔除的节点下标（严格按 Z-order 升序）。
    pub visible_indices: Vec<usize>,
    /// 全量节点（每节点 144 B，被剔除槽写入反向退化边界 `(0, 0, -10, -10)`）打包后的 `QuadInstance` 字节流。
    pub full_quad_bytes: Vec<u8>,
    /// 仅含可见节点的紧缩 `QuadInstance` 字节流（每可见节点 144 B）。
    pub compact_quad_bytes: Vec<u8>,
}

/// GPU 计算剔除回读校验结果。
#[derive(Clone, Debug)]
pub struct CanvasGpuCullReadback {
    /// GPU 写出的全量 `out_vis` 标志数组。
    pub vis_flags: Vec<u32>,
    /// GPU 写出的全量 144 B × N `out_quads` 原始字节流。
    pub quad_bytes: Vec<u8>,
    /// GPU 统计的可见节点数。
    pub visible_count: usize,
}

/// GPU 驱动无限画布渲染帧诊断统计。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasGpuRenderStats {
    /// 总上传节点数。
    pub total_nodes: usize,
    /// 派发的计算工作组数。
    pub workgroups_dispatched: u32,
    /// 本次渲染是否为剪裁区局部更新。
    pub partial_scissor: bool,
}

/// 不可变排序后的无限画布场景容器与 CPU 语义 Oracle。
#[derive(Clone, Debug)]
pub struct InfiniteCanvasScene {
    nodes: Vec<InfiniteCanvasNode>,
    grid: SpatialChunkGrid,
}

impl InfiniteCanvasScene {
    /// 按确定性 `(z_rank, id)` 升序整理节点并构建分块空间索引。
    #[must_use]
    pub fn from_nodes(mut nodes: Vec<InfiniteCanvasNode>, chunk_size: f32) -> Self {
        crate::sort_util::sort_by_u128_key(&mut nodes, |n| {
            (u128::from(n.z_rank) << 64) | u128::from(n.id)
        });
        let grid = SpatialChunkGrid::build(&nodes, chunk_size);
        Self { nodes, grid }
    }

    /// 场景总节点数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// 是否为空画布。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// 按确定性 Z-order 排序后的只读节点切片。
    #[must_use]
    pub fn nodes(&self) -> &[InfiniteCanvasNode] {
        &self.nodes
    }

    /// 底层分块空间索引引用。
    #[must_use]
    pub fn spatial_grid(&self) -> &SpatialChunkGrid {
        &self.grid
    }

    /// 将全部节点打包为紧凑的 32 B × N `GpuCanvasNode` 字节流供一次性 GPU 上传。
    #[must_use]
    pub fn pack_gpu_nodes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.nodes.len() * (GPU_CANVAS_NODE_STRIDE as usize));
        for &n in &self.nodes {
            n.pack_into(&mut out);
        }
        out
    }

    /// 执行 CPU 语义 Oracle 视锥 + 尺寸门槛剔除与 144 B `QuadInstance` 投影（与 `canvas_cull.wgsl` 逐项同源）。
    pub fn cull_oracle_cpu(
        &self,
        camera: &InfiniteCanvasCamera,
        is_linear_fp16: bool,
    ) -> Result<CanvasCpuOracleResult, GpuError> {
        let scale = camera.validate()?;
        let vp_w = camera.viewport_phys_width as f32;
        let vp_h = camera.viewport_phys_height as f32;
        let min_px = camera.min_size_phys_px;

        let n_len = self.nodes.len();
        let stride = QUAD_STRIDE as usize;
        let mut vis_flags = Vec::with_capacity(n_len);
        let mut visible_indices = Vec::new();
        let mut full_quad_bytes = vec![0u8; n_len * stride];
        let culled_quad_bytes = pack_canvas_quad_bytes(
            [0.0, 0.0, -10.0, -10.0],
            [0.0, 0.0, 0.0, 0.0],
            0.0,
            [0.0; 4],
            0u32,
        );
        let mut compact_quad_bytes = Vec::new();

        for (idx, n) in self.nodes.iter().enumerate() {
            let off = idx * stride;
            if !n.enabled || !n.has_finite_geometry() || n.color[3] == 0 {
                vis_flags.push(0u32);
                full_quad_bytes[off..off + stride].copy_from_slice(&culled_quad_bytes);
                continue;
            }
            let x0 = (n.x - camera.origin_x) * scale;
            let y0 = (n.y - camera.origin_y) * scale;
            let w_phys = n.width * scale;
            let h_phys = n.height * scale;
            let x1 = x0 + w_phys;
            let y1 = y0 + h_phys;

            let in_frustum = x1 > 0.0 && y1 > 0.0 && x0 < vp_w && y0 < vp_h;
            let passes_size = w_phys >= min_px && h_phys >= min_px && w_phys > 0.0 && h_phys > 0.0;
            let visible = in_frustum && passes_size;

            if !visible {
                vis_flags.push(0u32);
                full_quad_bytes[off..off + stride].copy_from_slice(&culled_quad_bytes);
                continue;
            }
            vis_flags.push(1u32);
            visible_indices.push(idx);

            let r_phys = (n.sanitized_corner_radius() * scale).clamp(0.0, 0.5 * w_phys.min(h_phys));
            let p_pack = if r_phys > 1e-6 {
                PACKED_ROUND_CORNER_P
            } else {
                0u32
            };
            let bg = rgba_to_target_f32(n.color, is_linear_fp16);
            let quad_bytes = pack_canvas_quad_bytes(
                [x0, y0, x1, y1],
                [0.0, 0.0, vp_w, vp_h],
                r_phys,
                bg,
                p_pack,
            );
            full_quad_bytes[off..off + stride].copy_from_slice(&quad_bytes);
            compact_quad_bytes.extend_from_slice(&quad_bytes);
        }

        Ok(CanvasCpuOracleResult {
            vis_flags,
            visible_indices,
            full_quad_bytes,
            compact_quad_bytes,
        })
    }

    /// 经 [`SpatialChunkGrid`] 执行 `O(1)` 块级最顶层可见节点命中测试（含精确圆角几何判定）。
    #[must_use]
    pub fn hit_test_screen(
        &self,
        camera: &InfiniteCanvasCamera,
        px_x: f32,
        px_y: f32,
    ) -> Option<u64> {
        let scale = camera.validate().ok()?;
        let vp_w = camera.viewport_phys_width as f32;
        let vp_h = camera.viewport_phys_height as f32;
        if !px_x.is_finite()
            || !px_y.is_finite()
            || !(0.0..vp_w).contains(&px_x)
            || !(0.0..vp_h).contains(&px_y)
        {
            return None;
        }
        let (wx, wy) = camera.screen_to_world(px_x, px_y);
        if !wx.is_finite() || !wy.is_finite() {
            return self.hit_test_oracle(camera, px_x, px_y);
        }
        // `screen_to_world` 的 `f32` 除法与正向 `(x - origin) * scale` 在块边界可能存在 1–2 ULP 舍入差，
        // 极小/次正规缩放还可能使 `(x - origin) * scale` 下溢至 `0.0`；以保守误差半径扫描覆盖的相邻块，
        // 容差跨越多块或触及 `i32` 索引边界时无缝退回线性扫描，保证全值域与暴力 Oracle 严格 0 偏差。
        let chunk_size = self.grid.chunk_size;
        let subnormal_err = f32::MIN_POSITIVE / scale;
        let span_err = chunk_size * (64.0 * f32::EPSILON);
        let eps_x = (wx.abs().max(camera.origin_x.abs()) + (px_x / scale).abs()).max(1.0)
            * 8.0
            * f32::EPSILON
            + subnormal_err
            + span_err;
        let eps_y = (wy.abs().max(camera.origin_y.abs()) + (px_y / scale).abs()).max(1.0)
            * 8.0
            * f32::EPSILON
            + subnormal_err
            + span_err;
        let fx0 = ((wx - eps_x) / chunk_size).floor();
        let fx1 = ((wx + eps_x) / chunk_size).floor();
        let fy0 = ((wy - eps_y) / chunk_size).floor();
        let fy1 = ((wy + eps_y) / chunk_size).floor();
        let valid_span = fx0.is_finite()
            && fx1.is_finite()
            && fy0.is_finite()
            && fy1.is_finite()
            && fx0 >= (i32::MIN as f32)
            && fx1 < (i32::MAX as f32)
            && fy0 >= (i32::MIN as f32)
            && fy1 < (i32::MAX as f32)
            && (fx1 - fx0) <= 16.0
            && (fy1 - fy0) <= 16.0;
        if !valid_span {
            return self.hit_test_oracle(camera, px_x, px_y);
        }
        let mut best_idx = self
            .grid
            .oversized_nodes()
            .iter()
            .rev()
            .copied()
            .find(|&idx| node_hit_at_phys(&self.nodes[idx], camera, scale, px_x, px_y));
        let cx0 = fx0 as i32;
        let cx1 = fx1 as i32;
        let cy0 = fy0 as i32;
        let cy1 = fy1 as i32;
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                if let Some(bucket) = self.grid.chunks.get(&(cx, cy))
                    && let Some(hit) =
                        bucket.iter().rev().copied().find(|&idx| {
                            node_hit_at_phys(&self.nodes[idx], camera, scale, px_x, px_y)
                        })
                {
                    best_idx = Some(best_idx.map_or(hit, |prev| prev.max(hit)));
                }
            }
        }
        best_idx.map(|idx| self.nodes[idx].id)
    }

    /// 全量反向扫描所有节点的暴力语义命中 Oracle（用于交叉验证空间分块索引 0 偏差）。
    #[must_use]
    pub fn hit_test_oracle(
        &self,
        camera: &InfiniteCanvasCamera,
        px_x: f32,
        px_y: f32,
    ) -> Option<u64> {
        let scale = camera.validate().ok()?;
        let vp_w = camera.viewport_phys_width as f32;
        let vp_h = camera.viewport_phys_height as f32;
        if !px_x.is_finite()
            || !px_y.is_finite()
            || !(0.0..vp_w).contains(&px_x)
            || !(0.0..vp_h).contains(&px_y)
        {
            return None;
        }
        for n in self.nodes.iter().rev() {
            if node_hit_at_phys(n, camera, scale, px_x, px_y) {
                return Some(n.id);
            }
        }
        None
    }

    /// 解析 CPU SDR 参考光栅器（输出 `Bgra8Unorm` 预乘字节流），用于跨后端有界容差（`<= 1 LSB`）验证。
    pub fn rasterize_analytical_sdr_bgra(
        &self,
        camera: &InfiniteCanvasCamera,
        clear_rgba: [u8; 4],
    ) -> Result<Vec<u8>, GpuError> {
        let scale = camera.validate()?;
        let w = camera.viewport_phys_width as usize;
        let h = camera.viewport_phys_height as usize;
        let vp_w = w as f32;
        let vp_h = h as f32;
        let clear_a = f32::from(clear_rgba[3]) / 255.0;
        let clear_pm = [
            (f32::from(clear_rgba[0]) / 255.0) * clear_a,
            (f32::from(clear_rgba[1]) / 255.0) * clear_a,
            (f32::from(clear_rgba[2]) / 255.0) * clear_a,
            clear_a,
        ];
        let mut fb = vec![clear_pm; w * h];
        let oracle = self.cull_oracle_cpu(camera, false)?;

        for &idx in &oracle.visible_indices {
            let n = &self.nodes[idx];
            let x0 = (n.x - camera.origin_x) * scale;
            let y0 = (n.y - camera.origin_y) * scale;
            let w_phys = n.width * scale;
            let h_phys = n.height * scale;
            let x1 = x0 + w_phys;
            let y1 = y0 + h_phys;
            let r_phys = (n.sanitized_corner_radius() * scale).clamp(0.0, 0.5 * w_phys.min(h_phys));

            let px0 = x0.floor().max(0.0) as usize;
            let py0 = y0.floor().max(0.0) as usize;
            let px1 = x1.ceil().min(vp_w).max(0.0) as usize;
            let py1 = y1.ceil().min(vp_h).max(0.0) as usize;
            let sa = f32::from(n.color[3]) / 255.0;
            let sr = (f32::from(n.color[0]) / 255.0) * sa;
            let sg = (f32::from(n.color[1]) / 255.0) * sa;
            let sb = (f32::from(n.color[2]) / 255.0) * sa;

            for py in py0..py1 {
                let cy = py as f32 + 0.5;
                let row_off = py * w;
                for px in px0..px1 {
                    let cx = px as f32 + 0.5;
                    let cov = analytical_rounded_rect_pixel_cov(cx, cy, x0, y0, x1, y1, r_phys);
                    if cov <= 0.0 {
                        continue;
                    }
                    let src_a = sa * cov;
                    let inv = 1.0 - src_a;
                    let dst = &mut fb[row_off + px];
                    dst[0] = sr * cov + dst[0] * inv;
                    dst[1] = sg * cov + dst[1] * inv;
                    dst[2] = sb * cov + dst[2] * inv;
                    dst[3] = src_a + dst[3] * inv;
                }
            }
        }

        let mut out = vec![0u8; w * h * 4];
        for (i, p) in fb.iter().enumerate() {
            let b = (p[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            let g = (p[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            let r = (p[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            let a = (p[3].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[i * 4] = b;
            out[i * 4 + 1] = g;
            out[i * 4 + 2] = r;
            out[i * 4 + 3] = a;
        }
        Ok(out)
    }
}

fn node_hit_at_phys(
    n: &InfiniteCanvasNode,
    camera: &InfiniteCanvasCamera,
    scale: f32,
    px_x: f32,
    px_y: f32,
) -> bool {
    if !n.enabled || !n.has_finite_geometry() || n.color[3] == 0 {
        return false;
    }
    let x0 = (n.x - camera.origin_x) * scale;
    let y0 = (n.y - camera.origin_y) * scale;
    let w_phys = n.width * scale;
    let h_phys = n.height * scale;
    let x1 = x0 + w_phys;
    let y1 = y0 + h_phys;
    if !(w_phys >= camera.min_size_phys_px
        && h_phys >= camera.min_size_phys_px
        && w_phys > 0.0
        && h_phys > 0.0)
    {
        return false;
    }
    if !(px_x >= x0 && px_x < x1 && px_y >= y0 && px_y < y1) {
        return false;
    }
    let r = (n.sanitized_corner_radius() * scale).clamp(0.0, 0.5 * w_phys.min(h_phys));
    if r <= 1e-6 {
        return true;
    }
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    let hx = 0.5 * w_phys - r;
    let hy = 0.5 * h_phys - r;
    let qx = (px_x - cx).abs() - hx;
    let qy = (px_y - cy).abs() - hy;
    if qx <= 0.0 || qy <= 0.0 {
        return true;
    }
    qx * qx + qy * qy <= r * r
}

fn analytical_rounded_rect_pixel_cov(
    px: f32,
    py: f32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    r: f32,
) -> f32 {
    let bx = (px + 0.5).min(x1) - (px - 0.5).max(x0);
    let by = (py + 0.5).min(y1) - (py - 0.5).max(y0);
    if bx <= 0.0 || by <= 0.0 {
        return 0.0;
    }
    let box_cov = bx.clamp(0.0, 1.0) * by.clamp(0.0, 1.0);
    if r <= 1e-6 {
        return box_cov;
    }
    // 若像素盒完全位于四个圆角外框之外，直接返回精确轴对齐面积。
    let in_left = (px - 0.5) < x0 + r;
    let in_right = (px + 0.5) > x1 - r;
    let in_top = (py - 0.5) < y0 + r;
    let in_bottom = (py + 0.5) > y1 - r;
    if !((in_left || in_right) && (in_top || in_bottom)) {
        return box_cov;
    }
    // 精确闭式 f64 圆弧-像素盒面积积分（零采样量化误差），与 GPU 解析 `corner_spandrel_area` 同源。
    let span_x0 = f64::from((px - 0.5).max(x0));
    let span_x1 = f64::from((px + 0.5).min(x1));
    let span_y0 = f64::from((py - 0.5).max(y0));
    let span_y1 = f64::from((py + 0.5).min(y1));
    let rf = f64::from(r);
    let x0d = f64::from(x0);
    let y0d = f64::from(y0);
    let x1d = f64::from(x1);
    let y1d = f64::from(y1);

    let mut spandrel = 0.0_f64;
    // 左上角圆心 (x0 + r, y0 + r)
    spandrel += exact_corner_outside_area(
        (x0d + rf - span_x1).max(0.0),
        (x0d + rf - span_x0).min(rf),
        (y0d + rf - span_y1).max(0.0),
        (y0d + rf - span_y0).min(rf),
        rf,
    );
    // 右上角圆心 (x1 - r, y0 + r)
    spandrel += exact_corner_outside_area(
        (span_x0 - (x1d - rf)).max(0.0),
        (span_x1 - (x1d - rf)).min(rf),
        (y0d + rf - span_y1).max(0.0),
        (y0d + rf - span_y0).min(rf),
        rf,
    );
    // 左下角圆心 (x0 + r, y1 - r)
    spandrel += exact_corner_outside_area(
        (x0d + rf - span_x1).max(0.0),
        (x0d + rf - span_x0).min(rf),
        (span_y0 - (y1d - rf)).max(0.0),
        (span_y1 - (y1d - rf)).min(rf),
        rf,
    );
    // 右下角圆心 (x1 - r, y1 - r)
    spandrel += exact_corner_outside_area(
        (span_x0 - (x1d - rf)).max(0.0),
        (span_x1 - (x1d - rf)).min(rf),
        (span_y0 - (y1d - rf)).max(0.0),
        (span_y1 - (y1d - rf)).min(rf),
        rf,
    );
    (f64::from(box_cov) - spandrel).clamp(0.0, 1.0) as f32
}

/// 计算第一象限子盒 `[u0, u1] × [v0, v1] ⊆ [0, r]^2` 落在圆 `u^2 + v^2 <= r^2` 外部的精确解析面积。
fn exact_corner_outside_area(u0: f64, u1: f64, v0: f64, v1: f64, r: f64) -> f64 {
    if u1 <= u0 || v1 <= v0 || r <= 0.0 {
        return 0.0;
    }
    let box_area = (u1 - u0) * (v1 - v0);
    let r2 = r * r;
    let ua = (r2 - v1 * v1).max(0.0).sqrt().clamp(u0, u1);
    let ub = (r2 - v0 * v0).max(0.0).sqrt().clamp(u0, u1);
    let antideriv = |u: f64| -> f64 {
        let clamped = (u / r).clamp(-1.0, 1.0);
        0.5 * (u * (r2 - u * u).max(0.0).sqrt() + r2 * clamped.asin())
    };
    let inside = (ua - u0) * (v1 - v0) + (antideriv(ub) - antideriv(ua)) - v0 * (ub - ua);
    (box_area - inside).max(0.0)
}

fn pack_canvas_quad_bytes(
    bounds: [f32; 4],
    clip_rect: [f32; 4],
    r_phys: f32,
    bg_color: [f32; 4],
    p_pack: u32,
) -> [u8; QUAD_STRIDE as usize] {
    let mut out = [0u8; QUAD_STRIDE as usize];
    let write_f4 = |buf: &mut [u8], off: usize, v: [f32; 4]| {
        for (i, f) in v.iter().enumerate() {
            buf[off + i * 4..off + (i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
    };
    write_f4(&mut out, 0, bounds);
    write_f4(&mut out, 16, clip_rect);
    write_f4(&mut out, 32, [r_phys; 4]);
    write_f4(&mut out, 48, [0.0; 4]);
    write_f4(&mut out, 64, bg_color);
    write_f4(&mut out, 80, [0.0; 4]);
    write_f4(&mut out, 96, [0.0; 4]);
    write_f4(&mut out, 112, [r_phys; 4]);
    let shape_clip = [0u32, 0u32, p_pack, p_pack];
    for (i, u) in shape_clip.iter().enumerate() {
        out[128 + i * 4..128 + (i + 1) * 4].copy_from_slice(&u.to_le_bytes());
    }
    out
}

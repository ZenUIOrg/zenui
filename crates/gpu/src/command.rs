//! 命令录制器（[`CommandRecorder`]）与渲染/计算通道、拷贝、清屏及呈现参数契约。

use std::ops::Range;

use crate::format::{Extent3d, Origin3d, RectU32, TargetOpacityClass, ViewportRect};
use crate::handle::{
    BindGroupId, BufferId, ComputePipelineId, RenderPipelineId, TextureId, TextureViewId,
};
use crate::transient::{AliasingBarrier, ResourceBarrier};

/// 线性/预乘清屏颜色（双精度通道便于无损映射至各后端 API）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClearColor {
    /// 红色通道。
    pub r: f64,
    /// 绿色通道。
    pub g: f64,
    /// 蓝色通道。
    pub b: f64,
    /// 透明通道。
    pub a: f64,
}

impl ClearColor {
    /// 透明黑 `(0, 0, 0, 0)`。
    pub const TRANSPARENT: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };
    /// 不透明黑 `(0, 0, 0, 1)`。
    pub const BLACK: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    /// 不透明白 `(1, 1, 1, 1)`。
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };

    /// 从 8-bit 预乘 RGBA 字节直接归一化构造清屏色（不再次乘以 Alpha）。
    #[must_use]
    pub fn from_premul_rgba8(rgba: [u8; 4]) -> Self {
        Self {
            r: f64::from(rgba[0]) / 255.0,
            g: f64::from(rgba[1]) / 255.0,
            b: f64::from(rgba[2]) / 255.0,
            a: f64::from(rgba[3]) / 255.0,
        }
    }

    /// 从 8-bit 直通（非预乘）RGBA 字节构造预乘清屏色。
    #[must_use]
    pub fn from_straight_rgba8(rgba: [u8; 4]) -> Self {
        let a = f64::from(rgba[3]) / 255.0;
        Self {
            r: (f64::from(rgba[0]) / 255.0) * a,
            g: (f64::from(rgba[1]) / 255.0) * a,
            b: (f64::from(rgba[2]) / 255.0) * a,
            a,
        }
    }
}

/// 附件进入通道时的加载语义。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LoadOp<T> {
    /// 保留原有内容（局部剪裁渲染与增量更新使用；别名首次激活禁止使用）。
    Load,
    /// 进入通道前清除为给定值。
    Clear(T),
    /// 丢弃旧内容（调用方承诺覆盖全部写入像素）。
    DontCare,
}

/// 附件退出通道时的存储语义。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StoreOp {
    /// 将写入结果写回纹理内存。
    #[default]
    Store,
    /// 丢弃附件内容（如不再读取的瞬态深度缓冲）。
    Discard,
}

/// 渲染通道单个颜色附件。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorAttachment {
    /// 目标纹理视图句柄。
    pub view: TextureViewId,
    /// 加载语义。
    pub load_op: LoadOp<ClearColor>,
    /// 存储语义。
    pub store_op: StoreOp,
}

/// 渲染通道深度附件。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthStencilAttachment {
    /// 深度纹理视图句柄。
    pub view: TextureViewId,
    /// 深度加载语义。
    pub depth_load_op: LoadOp<f32>,
    /// 深度存储语义。
    pub depth_store_op: StoreOp,
}

/// 图形渲染通道描述。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderPassDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 颜色附件切片。
    pub color_attachments: &'a [ColorAttachment],
    /// 可选深度附件。
    pub depth_stencil_attachment: Option<DepthStencilAttachment>,
    /// 本通道目标的不透明度类别（用于静态校验 LCD 双源混合合法性）。
    pub opacity_class: TargetOpacityClass,
}

/// 计算通道描述。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ComputePassDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
}

/// 索引缓冲元素宽度。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IndexFormat {
    /// 16-bit 无符号索引。
    Uint16,
    /// 32-bit 无符号索引。
    Uint32,
}

/// 纹理拷贝或上传的纹理侧定位信息。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureCopyOrigin {
    /// 目标或源纹理句柄。
    pub texture: TextureId,
    /// Mip 层级。
    pub mip_level: u32,
    /// 像素起点。
    pub origin: Origin3d,
}

/// 线性内存缓冲区中纹理数据的行步幅布局。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureDataLayout {
    /// 缓冲内起始字节偏移。
    pub offset: u64,
    /// 单行字节跨度（GPU 读回拷贝需满足后端对齐要求，通常 256 字节）。
    pub bytes_per_row: u32,
    /// 可选每层行数（3D 纹理必填）。
    pub rows_per_image: Option<u32>,
}

/// 交换链呈现参数（承接 `FLIP_SEQUENTIAL` `Present1(pDirtyRects)`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentParams<'a> {
    /// 局部脏矩形列表；空切片表示整帧呈现。
    pub dirty_rects: &'a [RectU32],
    /// 垂直同步间隔（`0` 为立即呈现，`1` 为单 VBlank 同步）。
    pub sync_interval: u32,
}

/// 录制前定容持久映射上传环分配出的稳定缓冲切片。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UploadRingSlice {
    /// 所属持久上传环缓冲句柄。
    pub buffer: BufferId,
    /// 字节偏移（已按调用方对齐要求对齐）。
    pub offset: u64,
    /// 本切片有效字节长度。
    pub size: u64,
}

/// 后端无关 GPU 命令录制契约。
///
/// 覆盖 Render-Graph v3 单命令队列有序多通道绘制、计算分派、拷贝上传、清屏与显式同步屏障。
pub trait CommandRecorder {
    /// 开启图形渲染通道。
    fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>);

    /// 结束当前图形渲染通道。
    fn end_render_pass(&mut self);

    /// 开启计算通道。
    fn begin_compute_pass(&mut self, desc: &ComputePassDescriptor<'_>);

    /// 结束当前计算通道。
    fn end_compute_pass(&mut self);

    /// 绑定当前图形渲染管线。
    fn set_pipeline(&mut self, pipeline: RenderPipelineId);

    /// 绑定当前计算管线。
    fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId);

    /// 绑定指定 group 的静态槽位资源组及可选动态 Uniform 偏移。
    fn set_bind_slots(&mut self, group: u32, bind_group: BindGroupId, dynamic_offsets: &[u32]);

    /// 绑定顶点或实例缓冲区。
    fn set_vertex_buffer(&mut self, slot: u32, buffer: BufferId, offset: u64, size: Option<u64>);

    /// 绑定索引缓冲区。
    fn set_index_buffer(
        &mut self,
        buffer: BufferId,
        format: IndexFormat,
        offset: u64,
        size: Option<u64>,
    );

    /// 写入根常量 / immediate data（对齐 4 字节）。
    fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]);

    /// 设置物理像素硬件裁剪矩形。
    fn set_scissor_rect(&mut self, rect: RectU32);

    /// 设置光栅视口与深度范围。
    fn set_viewport(&mut self, viewport: ViewportRect);

    /// 非索引绘制。
    fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>);

    /// 索引绘制。
    fn draw_indexed(&mut self, indices: Range<u32>, base_vertex: i32, instances: Range<u32>);

    /// 实例化绘制便捷入口（默认转发至 [`Self::draw`]）。
    fn draw_instanced(&mut self, vertices: Range<u32>, instance_count: u32, first_instance: u32) {
        self.draw(
            vertices,
            first_instance..first_instance.saturating_add(instance_count),
        );
    }

    /// 派发计算着色器工作组。
    fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32);

    /// 缓冲区到缓冲区拷贝。
    fn copy_buffer_to_buffer(
        &mut self,
        src: BufferId,
        src_offset: u64,
        dst: BufferId,
        dst_offset: u64,
        size: u64,
    );

    /// 纹理子区域到纹理拷贝。
    fn copy_texture_region(
        &mut self,
        src: TextureCopyOrigin,
        dst: TextureCopyOrigin,
        extent: Extent3d,
    );

    /// 纹理子区域拷贝至线性读回缓冲。
    fn copy_texture_to_buffer(
        &mut self,
        src: TextureCopyOrigin,
        dst: BufferId,
        layout: TextureDataLayout,
        extent: Extent3d,
    );

    /// 用指定清屏色清空目标纹理视图。
    fn clear_resource(&mut self, view: TextureViewId, color: ClearColor);

    /// 插入显式资源状态转换屏障。
    fn resource_barrier(&mut self, barriers: &[ResourceBarrier]);

    /// 插入瞬态 Placed-Heap 别名交接屏障。
    fn aliasing_barrier(&mut self, barriers: &[AliasingBarrier]);
}

//! Stage 4B-2：`Tier-1S` 0-LSB 滚动解耦的 GPU 非自别名像素搬移暂存纹理与规划器（`#![forbid(unsafe_code)]`）。
//!
//! D3D12 与 WebGPU 均禁止同一纹理内重叠区域 `CopyTextureRegion` 自别名搬移；
//! 本模块维护按需扩容的 `COPY_SRC | COPY_DST` 暂存纹理，以两次严格非自别名拷贝完成
//! `persistent[src_copy] -> scratch[0, 0] -> persistent[dst_copy]`，并在格式变更或 `Drop` 时立即释放。

use zenui_gpu::{
    CommandRecorder, Extent3d, Origin3d, RenderDevice, TextureCopyOrigin, TextureDescriptor,
    TextureFormat as GpuTextureFormat, TextureId, TextureUsages,
};

use crate::paint::{PaintCache, PaintFrame, PartialEncodePlan, plan_partial_encode_for_phys_rects};
use crate::scene::ScrollBlitOp;

use super::PlatformDevice;

/// 挂在 [`super::GpuRenderer`] 内的 `Tier-1S` 滚动搬移非自别名暂存纹理。
pub(super) struct OwnedScrollScratch {
    device: PlatformDevice,
    texture: TextureId,
    width: u32,
    height: u32,
    format: GpuTextureFormat,
}

impl OwnedScrollScratch {
    /// 获取或按 64px 桶扩容满足 `(width, height, format)` 的暂存纹理。
    pub(super) fn ensure(
        slot: &mut Option<Self>,
        device: &PlatformDevice,
        width: u32,
        height: u32,
        format: GpuTextureFormat,
    ) -> TextureId {
        let w = width.max(1);
        let h = height.max(1);
        if let Some(cur) = slot.as_ref()
            && cur.format == format
            && cur.width >= w
            && cur.height >= h
        {
            return cur.texture;
        }
        *slot = None;
        let max_dim = device.capabilities().max_texture_dimension_2d;
        let alloc_w = w.next_multiple_of(64).min(max_dim).max(w);
        let alloc_h = h.next_multiple_of(64).min(max_dim).max(h);
        let texture = device
            .create_texture(&TextureDescriptor::d2(
                Some("zenui tier1s scroll blit scratch"),
                alloc_w,
                alloc_h,
                format,
                TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
            ))
            .expect("tier1s scroll scratch texture");
        *slot = Some(Self {
            device: device.clone(),
            texture,
            width: alloc_w,
            height: alloc_h,
            format,
        });
        texture
    }
}

impl Drop for OwnedScrollScratch {
    fn drop(&mut self) {
        self.device.destroy_texture(self.texture);
    }
}

/// 校验并规划一次 `Tier-1S` 0-LSB 滚动搬移及其新暴露边缘条带/滚动条轨道局部重绘计划。
pub(super) fn try_plan_tier1s_scroll_blit(
    paint: &PaintCache,
    frame: &PaintFrame,
    width: u16,
    height: u16,
    scale: f32,
    gpu_fmt: GpuTextureFormat,
) -> Option<(ScrollBlitOp, PartialEncodePlan)> {
    let op = paint
        .plan_tier1s_scroll(
            (u32::from(width), u32::from(height)),
            gpu_fmt == GpuTextureFormat::Rgba16Float,
        )
        .ok()?;
    let phys_rects: Vec<vello_common::kurbo::Rect> = op
        .repaint_rects
        .iter()
        .map(|r| {
            vello_common::kurbo::Rect::new(
                f64::from(r.x),
                f64::from(r.y),
                f64::from(r.x.saturating_add(r.width)),
                f64::from(r.y.saturating_add(r.height)),
            )
        })
        .collect();
    let plan = plan_partial_encode_for_phys_rects(frame, phys_rects, scale, width, height)?;
    plan.active_filter_spans.is_empty().then_some((op, plan))
}

/// 提取局部编码计划的非空物理裁剪矩形列表 `[x, y, w, h]`。
pub(super) fn plan_clear_rects(plan: &PartialEncodePlan) -> Vec<[u32; 4]> {
    plan.clear_rects
        .iter()
        .filter_map(|r| {
            let w = u32::from(r.x1.saturating_sub(r.x0));
            let h = u32::from(r.y1.saturating_sub(r.y0));
            (w > 0 && h > 0).then_some([u32::from(r.x0), u32::from(r.y0), w, h])
        })
        .collect()
}

/// 经 `scratch` 执行两次非自别名 `copy_texture_region` 将存活像素从 `op.src_copy` 搬移至 `op.dst_copy`。
pub(super) fn record_tier1s_scroll_copy<R: CommandRecorder>(
    recorder: &mut R,
    device: &PlatformDevice,
    scratch: &mut Option<OwnedScrollScratch>,
    persistent_tex: TextureId,
    gpu_fmt: GpuTextureFormat,
    op: &ScrollBlitOp,
) {
    let scratch_tex = OwnedScrollScratch::ensure(
        scratch,
        device,
        op.src_copy.width,
        op.src_copy.height,
        gpu_fmt,
    );
    let copy_ext = Extent3d::d2(op.src_copy.width, op.src_copy.height);
    recorder.copy_texture_region(
        TextureCopyOrigin {
            texture: persistent_tex,
            mip_level: 0,
            origin: Origin3d {
                x: op.src_copy.x,
                y: op.src_copy.y,
                z: 0,
            },
        },
        TextureCopyOrigin {
            texture: scratch_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        copy_ext,
    );
    recorder.copy_texture_region(
        TextureCopyOrigin {
            texture: scratch_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        TextureCopyOrigin {
            texture: persistent_tex,
            mip_level: 0,
            origin: Origin3d {
                x: op.dst_copy.x,
                y: op.dst_copy.y,
                z: 0,
            },
        },
        copy_ext,
    );
}

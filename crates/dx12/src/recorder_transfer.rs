//! `Dx12CommandRecorder` 拷贝、清屏与显式状态/别名屏障命令实现。

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_ALIASING_BARRIER,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_ALIASING, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_DEPTH_WRITE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_DATA_PITCH_ALIGNMENT, D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT,
};
use zenui_gpu::{
    AliasingBarrier, BarrierResource, BufferId, BufferUsages, ClearColor, Extent3d,
    ResourceBarrier, TextureCopyOrigin, TextureDataLayout, TextureUsages, TextureViewId,
    TransientFirstUseOp,
};

use crate::conv::{to_d3d12_resource_state, to_dxgi_view_format};
use crate::device_transfer::mip_extent;
use crate::recorder::{Dx12CommandRecorder, TrackedResourceKind, TrackedState};

impl Dx12CommandRecorder {
    pub(crate) fn copy_buffer_to_buffer_impl(
        &mut self,
        src: BufferId,
        src_offset: u64,
        dst: BufferId,
        dst_offset: u64,
        size: u64,
    ) {
        if !self.require_no_active_pass("copy_buffer_to_buffer") {
            return;
        }
        let resolved = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            match (st.buffers.get(&src.raw()), st.buffers.get(&dst.raw())) {
                (Some(sb), Some(db)) => Ok((
                    sb.resource.clone(),
                    sb.logical_size,
                    sb.usage,
                    sb.state,
                    sb.is_fixed_state,
                    db.resource.clone(),
                    db.logical_size,
                    db.usage,
                    db.state,
                    db.is_fixed_state,
                )),
                (None, _) => Err(format!("unknown copy src buffer {}", src.raw())),
                (_, None) => Err(format!("unknown copy dst buffer {}", dst.raw())),
            }
        };
        let (
            src_res,
            src_len,
            src_usage,
            src_state,
            src_fixed,
            dst_res,
            dst_len,
            dst_usage,
            dst_state,
            dst_fixed,
        ) = match resolved {
            Ok(v) => v,
            Err(msg) => {
                self.latch_invalid(msg);
                return;
            }
        };
        if !src_usage.contains(BufferUsages::COPY_SRC)
            || !dst_usage.contains(BufferUsages::COPY_DST)
        {
            self.latch_invalid("copy_buffer_to_buffer missing COPY_SRC or COPY_DST usage");
            return;
        }
        if (src_fixed && src_state != D3D12_RESOURCE_STATE_GENERIC_READ)
            || (dst_fixed && dst_state != D3D12_RESOURCE_STATE_COPY_DEST)
        {
            self.latch_invalid(
                "copy_buffer_to_buffer incompatible with fixed-state UPLOAD/READBACK heap",
            );
            return;
        }
        if src == dst {
            self.latch_invalid("copy_buffer_to_buffer forbids copying within the same buffer");
            return;
        }
        if src_offset.checked_add(size).is_none_or(|e| e > src_len)
            || dst_offset.checked_add(size).is_none_or(|e| e > dst_len)
        {
            self.latch_invalid("copy_buffer_to_buffer range out of bounds");
            return;
        }
        if size == 0 {
            return;
        }
        self.ensure_state(
            TrackedResourceKind::Buffer(src),
            &src_res,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            src_fixed,
        );
        self.ensure_state(
            TrackedResourceKind::Buffer(dst),
            &dst_res,
            D3D12_RESOURCE_STATE_COPY_DEST,
            dst_fixed,
        );
        self.kept_alive_resources.push(src_res.clone());
        self.kept_alive_resources.push(dst_res.clone());
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 源与目标缓冲均已通过越界、用途与状态屏障校验。
            unsafe {
                list.CopyBufferRegion(&dst_res, dst_offset, &src_res, src_offset, size);
            }
        }
    }

    pub(crate) fn copy_texture_region_impl(
        &mut self,
        src: TextureCopyOrigin,
        dst: TextureCopyOrigin,
        extent: Extent3d,
    ) {
        if !self.require_no_active_pass("copy_texture_region") {
            return;
        }
        let resolved = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            match (
                st.textures.get(&src.texture.raw()),
                st.textures.get(&dst.texture.raw()),
            ) {
                (Some(stex), Some(dtex)) => Ok((
                    stex.resource().clone(),
                    stex.dimension,
                    stex.size,
                    stex.mip_level_count,
                    stex.format,
                    stex.usage,
                    dtex.resource().clone(),
                    dtex.dimension,
                    dtex.size,
                    dtex.mip_level_count,
                    dtex.format,
                    dtex.usage,
                )),
                (None, _) => Err(format!("unknown copy src texture {}", src.texture.raw())),
                (_, None) => Err(format!("unknown copy dst texture {}", dst.texture.raw())),
            }
        };
        let (
            src_res,
            src_dim,
            src_size,
            src_mips,
            src_fmt,
            src_usage,
            dst_res,
            dst_dim,
            dst_size,
            dst_mips,
            dst_fmt,
            dst_usage,
        ) = match resolved {
            Ok(v) => v,
            Err(msg) => {
                self.latch_invalid(msg);
                return;
            }
        };
        if !src_usage.contains(TextureUsages::COPY_SRC)
            || !dst_usage.contains(TextureUsages::COPY_DST)
        {
            self.latch_invalid("copy_texture_region missing COPY_SRC or COPY_DST usage");
            return;
        }
        if src_fmt != dst_fmt || src_dim != dst_dim {
            self.latch_invalid(
                "copy_texture_region requires matching texture format and dimension",
            );
            return;
        }
        if src_fmt.is_depth() {
            self.latch_invalid("copy_texture_region does not support depth formats");
            return;
        }
        if src.mip_level >= src_mips || dst.mip_level >= dst_mips {
            self.latch_invalid("copy_texture_region mip_level out of range");
            return;
        }
        if src.texture == dst.texture && src.mip_level == dst.mip_level {
            self.latch_invalid("copy_texture_region forbids copying within the same subresource");
            return;
        }
        let smip = mip_extent(src_size, src_dim, src.mip_level);
        let dmip = mip_extent(dst_size, dst_dim, dst.mip_level);
        if src
            .origin
            .x
            .checked_add(extent.width)
            .is_none_or(|e| e > smip.width)
            || src
                .origin
                .y
                .checked_add(extent.height)
                .is_none_or(|e| e > smip.height)
            || src
                .origin
                .z
                .checked_add(extent.depth_or_array_layers)
                .is_none_or(|e| e > smip.depth_or_array_layers)
            || dst
                .origin
                .x
                .checked_add(extent.width)
                .is_none_or(|e| e > dmip.width)
            || dst
                .origin
                .y
                .checked_add(extent.height)
                .is_none_or(|e| e > dmip.height)
            || dst
                .origin
                .z
                .checked_add(extent.depth_or_array_layers)
                .is_none_or(|e| e > dmip.depth_or_array_layers)
        {
            self.latch_invalid("copy_texture_region origin + extent exceeds mip bounds");
            return;
        }
        if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
            return;
        }

        self.ensure_state(
            TrackedResourceKind::Texture(src.texture),
            &src_res,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            false,
        );
        self.ensure_state(
            TrackedResourceKind::Texture(dst.texture),
            &dst_res,
            D3D12_RESOURCE_STATE_COPY_DEST,
            false,
        );
        self.kept_alive_resources.push(src_res.clone());
        self.kept_alive_resources.push(dst_res.clone());

        let src_loc = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(src_res)),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: src.mip_level,
            },
        };
        let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(dst_res)),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: dst.mip_level,
            },
        };
        let src_box = D3D12_BOX {
            left: src.origin.x,
            top: src.origin.y,
            front: src.origin.z,
            right: src.origin.x + extent.width,
            bottom: src.origin.y + extent.height,
            back: src.origin.z + extent.depth_or_array_layers,
        };
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 源与目标纹理子资源及裁剪盒均已校验在界内并完成状态屏障转换。
            unsafe {
                list.CopyTextureRegion(
                    &dst_loc,
                    dst.origin.x,
                    dst.origin.y,
                    dst.origin.z,
                    &src_loc,
                    Some(&src_box),
                );
            }
        }
        drop(std::mem::ManuallyDrop::into_inner(src_loc.pResource));
        drop(std::mem::ManuallyDrop::into_inner(dst_loc.pResource));
    }

    pub(crate) fn copy_texture_to_buffer_impl(
        &mut self,
        src: TextureCopyOrigin,
        dst: BufferId,
        layout: TextureDataLayout,
        extent: Extent3d,
    ) {
        if !self.require_no_active_pass("copy_texture_to_buffer") {
            return;
        }
        let resolved = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            match (
                st.textures.get(&src.texture.raw()),
                st.buffers.get(&dst.raw()),
            ) {
                (Some(stex), Some(dbuf)) => Ok((
                    stex.resource().clone(),
                    stex.dimension,
                    stex.size,
                    stex.mip_level_count,
                    stex.format,
                    stex.usage,
                    dbuf.resource.clone(),
                    dbuf.logical_size,
                    dbuf.usage,
                    dbuf.state,
                    dbuf.is_fixed_state,
                )),
                (None, _) => Err(format!("unknown copy src texture {}", src.texture.raw())),
                (_, None) => Err(format!("unknown copy dst buffer {}", dst.raw())),
            }
        };
        let (
            src_res,
            src_dim,
            src_size,
            src_mips,
            src_fmt,
            src_usage,
            dst_res,
            dst_len,
            dst_usage,
            dst_state,
            dst_fixed,
        ) = match resolved {
            Ok(v) => v,
            Err(msg) => {
                self.latch_invalid(msg);
                return;
            }
        };
        if !src_usage.contains(TextureUsages::COPY_SRC)
            || !dst_usage.contains(BufferUsages::COPY_DST)
        {
            self.latch_invalid("copy_texture_to_buffer missing COPY_SRC or COPY_DST usage");
            return;
        }
        if dst_fixed && dst_state != D3D12_RESOURCE_STATE_COPY_DEST {
            self.latch_invalid("copy_texture_to_buffer cannot copy into an UPLOAD heap buffer");
            return;
        }
        if src_fmt.is_depth() {
            self.latch_invalid("copy_texture_to_buffer does not support depth formats");
            return;
        }
        if src.mip_level >= src_mips {
            self.latch_invalid("copy_texture_to_buffer mip_level out of bounds");
            return;
        }
        if !layout
            .bytes_per_row
            .is_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT)
        {
            self.latch_invalid(format!(
                "copy_texture_to_buffer bytes_per_row {} must be 256-byte aligned",
                layout.bytes_per_row
            ));
            return;
        }
        if !layout
            .offset
            .is_multiple_of(u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT))
        {
            self.latch_invalid(format!(
                "copy_texture_to_buffer offset {} must be 512-byte aligned on D3D12",
                layout.offset
            ));
            return;
        }
        let smip = mip_extent(src_size, src_dim, src.mip_level);
        if src
            .origin
            .x
            .checked_add(extent.width)
            .is_none_or(|e| e > smip.width)
            || src
                .origin
                .y
                .checked_add(extent.height)
                .is_none_or(|e| e > smip.height)
            || src
                .origin
                .z
                .checked_add(extent.depth_or_array_layers)
                .is_none_or(|e| e > smip.depth_or_array_layers)
        {
            self.latch_invalid("copy_texture_to_buffer source region exceeds mip bounds");
            return;
        }
        if layout.offset > dst_len {
            self.latch_invalid("copy_texture_to_buffer offset exceeds destination buffer size");
            return;
        }
        if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
            return;
        }
        let row_bytes = extent.width.saturating_mul(src_fmt.bytes_per_pixel());
        if layout.bytes_per_row < row_bytes {
            self.latch_invalid("copy_texture_to_buffer bytes_per_row smaller than row width");
            return;
        }
        if extent.depth_or_array_layers > 1 && layout.rows_per_image.is_none() {
            self.latch_invalid(
                "copy_texture_to_buffer for 3D textures requires explicit rows_per_image",
            );
            return;
        }
        let rows_per_image = layout.rows_per_image.unwrap_or(extent.height);
        if rows_per_image < extent.height {
            self.latch_invalid("copy_texture_to_buffer rows_per_image smaller than extent.height");
            return;
        }
        if extent.depth_or_array_layers > 1 && rows_per_image != extent.height {
            self.latch_invalid(
                "copy_texture_to_buffer for 3D textures requires rows_per_image == extent.height on D3D12",
            );
            return;
        }
        let needed = layout.offset.checked_add(
            u64::from(layout.bytes_per_row)
                .saturating_mul(u64::from(rows_per_image))
                .saturating_mul(u64::from(extent.depth_or_array_layers - 1))
                .saturating_add(
                    u64::from(layout.bytes_per_row).saturating_mul(u64::from(extent.height)),
                ),
        );
        if needed.is_none_or(|e| e > dst_len) {
            self.latch_invalid("copy_texture_to_buffer destination buffer too small");
            return;
        }

        self.ensure_state(
            TrackedResourceKind::Texture(src.texture),
            &src_res,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            false,
        );
        self.ensure_state(
            TrackedResourceKind::Buffer(dst),
            &dst_res,
            D3D12_RESOURCE_STATE_COPY_DEST,
            dst_fixed,
        );
        self.kept_alive_resources.push(src_res.clone());
        self.kept_alive_resources.push(dst_res.clone());

        let src_loc = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(src_res)),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: src.mip_level,
            },
        };
        let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(dst_res)),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: layout.offset,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: to_dxgi_view_format(src_fmt),
                        Width: extent.width,
                        Height: extent.height,
                        Depth: extent.depth_or_array_layers,
                        RowPitch: layout.bytes_per_row,
                    },
                },
            },
        };
        let src_box = D3D12_BOX {
            left: src.origin.x,
            top: src.origin.y,
            front: src.origin.z,
            right: src.origin.x + extent.width,
            bottom: src.origin.y + extent.height,
            back: src.origin.z + extent.depth_or_array_layers,
        };
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 源子资源与目标缓冲布局均满足 256B 行对齐与 512B 偏移对齐。
            unsafe {
                list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, Some(&src_box));
            }
        }
        drop(std::mem::ManuallyDrop::into_inner(src_loc.pResource));
        drop(std::mem::ManuallyDrop::into_inner(dst_loc.pResource));
    }

    pub(crate) fn clear_resource_impl(&mut self, view: TextureViewId, color: ClearColor) {
        if !self.require_no_active_pass("clear_resource") {
            return;
        }
        let resolved = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            match st.texture_views.get(&view.raw()) {
                None => Err(format!("unknown clear_resource view {}", view.raw())),
                Some(v) => {
                    if !st.textures.contains_key(&v.texture_id.raw()) {
                        Err(format!(
                            "clear_resource view {} backing texture {} has been destroyed",
                            view.raw(),
                            v.texture_id.raw()
                        ))
                    } else if v.mip_level_count != 1 {
                        Err(String::from(
                            "clear_resource view must target exactly 1 mip level",
                        ))
                    } else if let Some(rtv) = v.rtv_handle {
                        Ok((v.texture_id, v.resource.clone(), rtv))
                    } else {
                        Err(String::from(
                            "clear_resource requires a color RENDER_ATTACHMENT view",
                        ))
                    }
                }
            }
        };
        let (tex_id, res, rtv) = match resolved {
            Ok(v) => v,
            Err(msg) => {
                self.latch_invalid(msg);
                return;
            }
        };
        self.ensure_state(
            TrackedResourceKind::Texture(tex_id),
            &res,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            false,
        );
        self.mark_aliasing_initialized(tex_id, &res, D3D12_RESOURCE_STATE_RENDER_TARGET);
        self.kept_alive_resources.push(res);
        if let Some(ref list) = self.cmd_list {
            let rgba = [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ];
            // SAFETY: 纹理已处于 `RENDER_TARGET` 状态且 RTV 句柄有效。
            unsafe {
                list.ClearRenderTargetView(rtv, &rgba, None);
            }
        }
    }

    pub(crate) fn resource_barrier_impl(&mut self, barriers: &[ResourceBarrier]) {
        if !self.require_no_active_pass("resource_barrier") {
            return;
        }
        for barrier in barriers {
            let after = to_d3d12_resource_state(barrier.after);
            match barrier.resource {
                BarrierResource::Texture(id) => {
                    let res = {
                        let st = self.device.inner.state.lock().expect("dx12 state lock");
                        st.textures.get(&id.raw()).map(|t| t.resource().clone())
                    };
                    let Some(res) = res else {
                        self.latch_invalid(format!("unknown barrier texture {}", id.raw()));
                        return;
                    };
                    self.ensure_state(TrackedResourceKind::Texture(id), &res, after, false);
                    self.kept_alive_resources.push(res);
                }
                BarrierResource::Buffer(id) => {
                    let info = {
                        let st = self.device.inner.state.lock().expect("dx12 state lock");
                        st.buffers
                            .get(&id.raw())
                            .map(|b| (b.resource.clone(), b.is_fixed_state))
                    };
                    let Some((res, fixed)) = info else {
                        self.latch_invalid(format!("unknown barrier buffer {}", id.raw()));
                        return;
                    };
                    self.ensure_state(TrackedResourceKind::Buffer(id), &res, after, fixed);
                    self.kept_alive_resources.push(res);
                }
            }
        }
    }

    pub(crate) fn aliasing_barrier_impl(&mut self, barriers: &[AliasingBarrier]) {
        if !self.require_no_active_pass("aliasing_barrier") {
            return;
        }
        for barrier in barriers {
            let resolved = (|| -> Result<_, String> {
                let st = self.device.inner.state.lock().expect("dx12 state lock");
                let after_tex = st.textures.get(&barrier.after.raw()).ok_or_else(|| {
                    format!(
                        "aliasing_barrier unknown after texture {}",
                        barrier.after.raw()
                    )
                })?;
                if after_tex.heap_class != Some(barrier.heap_class) {
                    return Err(format!(
                        "aliasing_barrier after texture {} heap_class {:?} != {:?}",
                        barrier.after.raw(),
                        after_tex.heap_class,
                        barrier.heap_class
                    ));
                }
                let before_res = if let Some(bid) = barrier.before {
                    let btex = st.textures.get(&bid.raw()).ok_or_else(|| {
                        format!("aliasing_barrier unknown before texture {}", bid.raw())
                    })?;
                    if btex.heap_class != Some(barrier.heap_class) {
                        return Err(String::from(
                            "aliasing_barrier before/after heap_class mismatch",
                        ));
                    }
                    Some(btex.resource().clone())
                } else {
                    None
                };
                Ok((
                    before_res,
                    after_tex.resource().clone(),
                    after_tex.state,
                    after_tex.format.is_depth(),
                ))
            })();
            let (before_res, after_res, after_dev_state, is_depth) = match resolved {
                Ok(v) => v,
                Err(msg) => {
                    self.latch_invalid(msg);
                    return;
                }
            };
            if let Some(ref br) = before_res {
                self.kept_alive_resources.push(br.clone());
            }
            self.kept_alive_resources.push(after_res.clone());

            let barriers = [D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                        pResourceBefore: std::mem::ManuallyDrop::new(before_res),
                        pResourceAfter: std::mem::ManuallyDrop::new(Some(after_res.clone())),
                    }),
                },
            }];
            if let Some(ref list) = self.cmd_list {
                // SAFETY: 前后资源同属同一 `D3D12_RESOURCE_HEAP_TIER_1` 互斥堆分类，发出合法别名屏障。
                unsafe {
                    list.ResourceBarrier(&barriers);
                }
            }
            for mut d3d_barrier in barriers {
                // SAFETY: 释放由 `ManuallyDrop` 包装的 `ID3D12Resource` 引用计数，杜绝 COM 泄漏。
                unsafe {
                    let al = std::mem::ManuallyDrop::take(&mut d3d_barrier.Anonymous.Aliasing);
                    drop(std::mem::ManuallyDrop::into_inner(al.pResourceBefore));
                    drop(std::mem::ManuallyDrop::into_inner(al.pResourceAfter));
                }
            }

            // 以设备权威状态 `after_dev_state` 初始化跟踪条目，确保 `fixup_list` 绝不在 `ALIASING` 屏障前
            // 提前对非活动别名资源发射转换屏障；随后的 `ensure_state` 在主命令列表内紧接别名屏障之后完成转换。
            self.tracked
                .entry(TrackedResourceKind::Texture(barrier.after))
                .or_insert_with(|| TrackedState {
                    resource: after_res.clone(),
                    first_state: after_dev_state,
                    current_state: after_dev_state,
                    is_fixed_state: false,
                    requires_aliasing_init: false,
                    cleared_or_discarded_aliasing: false,
                });

            let target_state = if is_depth {
                D3D12_RESOURCE_STATE_DEPTH_WRITE
            } else {
                D3D12_RESOURCE_STATE_RENDER_TARGET
            };
            match barrier.first_use {
                TransientFirstUseOp::Discard => {
                    self.ensure_state(
                        TrackedResourceKind::Texture(barrier.after),
                        &after_res,
                        target_state,
                        false,
                    );
                    if let Some(ref list) = self.cmd_list {
                        // SAFETY: 刚完成别名交接，立即执行 `DiscardResource` 清除旧 DCC/HTILE 元数据。
                        unsafe {
                            list.DiscardResource(&after_res, None);
                        }
                    }
                    self.mark_aliasing_initialized(barrier.after, &after_res, target_state);
                }
                TransientFirstUseOp::Clear => {
                    self.ensure_state(
                        TrackedResourceKind::Texture(barrier.after),
                        &after_res,
                        target_state,
                        false,
                    );
                    if let Some(entry) = self
                        .tracked
                        .get_mut(&TrackedResourceKind::Texture(barrier.after))
                    {
                        entry.requires_aliasing_init = true;
                        entry.cleared_or_discarded_aliasing = false;
                    }
                }
            }
            self.aliasing_barriers_count = self.aliasing_barriers_count.saturating_add(1);
        }
    }
}

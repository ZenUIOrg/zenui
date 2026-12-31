//! `Dx12Device` 数据传输、上传环、同步读回、纹理描述校验与 D3D12 屏障构造辅助。

use std::ptr;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_READBACK, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES,
    D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_DATA_PITCH_ALIGNMENT,
    D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandList,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::Interface;
use zenui_gpu::{
    BackendCapabilities, BufferId, BufferUsages, Extent3d, ExternalTextureDesc,
    ExternalTextureHandle, GpuError, ReadbackPixels, RenderDevice, TextureCopyOrigin,
    TextureDataLayout, TextureDescriptor, TextureDimension, TextureFormat, TextureId,
    TextureUsages, TextureViewDescriptor, TextureViewId, UploadRingSlice,
};

use crate::conv::{map_win32_error, to_dxgi_view_format};
use crate::device::{
    Dx12Buffer, Dx12Device, Dx12ExternalTexture, Dx12Texture, PendingUploadOp, RetiredEntry,
    TextureBacking,
};
use crate::heaps::MappedUploadChunk;

impl Dx12Device {
    /// 采纳外部或交换链已创建的 `ID3D12Resource` 为 [`TextureId`] 与 [`TextureViewId`]（不参与瞬态别名池）。
    pub(crate) fn adopt_external_texture_resource(
        &self,
        resource: ID3D12Resource,
        size: Extent3d,
        format: TextureFormat,
        usage: TextureUsages,
        initial_state: D3D12_RESOURCE_STATES,
        is_surface_frame: bool,
    ) -> Result<(TextureId, TextureViewId), GpuError> {
        let tex_raw = self.alloc_raw_id();
        let tex_id = TextureId::from_raw(tex_raw).expect("non-zero id");
        {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.textures.insert(
                tex_raw,
                Dx12Texture {
                    backing: TextureBacking::External(resource),
                    dimension: TextureDimension::D2,
                    size,
                    mip_level_count: 1,
                    format,
                    usage,
                    state: initial_state,
                    heap_class: None,
                    needs_aliasing_first_use: false,
                    is_surface_frame,
                },
            );
        }
        match self.create_texture_view_inner(
            tex_id,
            &TextureViewDescriptor::default(),
            is_surface_frame,
        ) {
            Ok(view_id) => Ok((tex_id, view_id)),
            Err(err) => {
                self.destroy_texture(tex_id);
                Err(err)
            }
        }
    }

    /// 供 `Dx12Surface::present` 使用：若目标后备缓冲未处于指定状态，发射单次转换屏障并提交。
    pub(crate) fn ensure_texture_state_on_queue(
        &self,
        texture: TextureId,
        target_state: D3D12_RESOURCE_STATES,
    ) -> Result<(), GpuError> {
        let _submit_guard = self
            .inner
            .queue_submit_lock
            .lock()
            .expect("queue submit lock");
        self.flush_pending_uploads_locked()?;

        let (res, cur_state) = {
            let st = self.inner.state.lock().expect("dx12 state lock");
            let Some(tex) = st.textures.get(&texture.raw()) else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("unknown texture id {}", texture.raw()),
                });
            };
            (tex.resource().clone(), tex.state)
        };
        if cur_state == target_state {
            return Ok(());
        }

        let completed = self.completed_fence_value();
        let alloc = {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.poll_retirements(completed);
            st.acquire_command_allocator(&self.inner.device, completed)?
        };
        // SAFETY: 创建临时屏障命令列表、写入单条状态转换屏障后关闭并提交主队列。
        let cmd_list: ID3D12GraphicsCommandList = unsafe {
            let list: ID3D12GraphicsCommandList = self
                .inner
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .map_err(|e| map_win32_error("CreateCommandList(transition)", e))?;
            emit_transition(&list, &res, cur_state, target_state);
            list.Close()
                .map_err(|e| map_win32_error("CommandList::Close(transition)", e))?;
            list
        };
        let lists: [Option<ID3D12CommandList>; 1] = [Some(cmd_list.cast().expect("cmd list cast"))];
        // SAFETY: 主队列在 `queue_submit_lock` 下串行提交命令列表并发射围栏。
        unsafe {
            self.inner.queue.ExecuteCommandLists(&lists);
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.last_submitted_fence = st.last_submitted_fence.wrapping_add(1);
            let fv = st.last_submitted_fence;
            self.inner
                .queue
                .Signal(&self.inner.fence, fv)
                .map_err(|e| map_win32_error("CommandQueue::Signal", e))?;
            if let Some(tex) = st.textures.get_mut(&texture.raw()) {
                tex.state = target_state;
            }
            st.cmd_allocator_pool.push((fv, alloc));
        }
        Ok(())
    }

    /// 在持有 `queue_submit_lock` 的前提下，排空所有 `pending_uploads` 到前置命令列表。
    pub(crate) fn flush_pending_uploads_locked(&self) -> Result<(), GpuError> {
        let (ops, chunks) = {
            let mut pending = self
                .inner
                .pending_uploads
                .lock()
                .expect("pending uploads lock");
            if pending.ops.is_empty() {
                return Ok(());
            }
            (
                std::mem::take(&mut pending.ops),
                std::mem::take(&mut pending.staging_chunks),
            )
        };

        let completed = self.completed_fence_value();
        let alloc = {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.poll_retirements(completed);
            st.acquire_command_allocator(&self.inner.device, completed)?
        };
        // SAFETY: 在 `queue_submit_lock` 下录制上传拷贝列表并提交。
        let cmd_list: ID3D12GraphicsCommandList = unsafe {
            self.inner
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .map_err(|e| map_win32_error("CreateCommandList(uploads)", e))?
        };

        let mut st = self.inner.state.lock().expect("dx12 state lock");

        for op in ops {
            match op {
                PendingUploadOp::Buffer {
                    src_res,
                    src_offset,
                    dst_id,
                    dst_res,
                    dst_offset,
                    size,
                } => {
                    if let Some(buf) = st.buffers.get_mut(&dst_id.raw()) {
                        if !buf.is_fixed_state && buf.state != D3D12_RESOURCE_STATE_COPY_DEST {
                            // SAFETY: 目标缓冲状态与跟踪表严格同步，发出合法状态转换。
                            unsafe {
                                emit_transition(
                                    &cmd_list,
                                    &dst_res,
                                    buf.state,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                );
                            }
                            buf.state = D3D12_RESOURCE_STATE_COPY_DEST;
                        }
                    } else if let Some(state) = st.destroyed_buffer_states.get_mut(&dst_id.raw()) {
                        if *state != D3D12_RESOURCE_STATE_COPY_DEST {
                            // SAFETY: 目标缓冲在未提交录制器存活期间销毁，按墓碑权威状态发出转换。
                            unsafe {
                                emit_transition(
                                    &cmd_list,
                                    &dst_res,
                                    *state,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                );
                            }
                            *state = D3D12_RESOURCE_STATE_COPY_DEST;
                        }
                    } else {
                        continue;
                    }
                    // SAFETY: 源与目标偏移和长度均已通过边界校验，源位于 UPLOAD 堆 `GENERIC_READ`。
                    unsafe {
                        cmd_list.CopyBufferRegion(&dst_res, dst_offset, &src_res, src_offset, size);
                    }
                }
                PendingUploadOp::Texture {
                    src_res,
                    footprint,
                    dst_id,
                    dst_res,
                    dst_subresource,
                    dst_origin,
                } => {
                    if let Some(tex) = st.textures.get_mut(&dst_id.raw()) {
                        if tex.state != D3D12_RESOURCE_STATE_COPY_DEST {
                            // SAFETY: 纹理状态与跟踪表严格同步。
                            unsafe {
                                emit_transition(
                                    &cmd_list,
                                    &dst_res,
                                    tex.state,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                );
                            }
                            tex.state = D3D12_RESOURCE_STATE_COPY_DEST;
                        }
                    } else if let Some(state) = st.destroyed_texture_states.get_mut(&dst_id.raw()) {
                        if *state != D3D12_RESOURCE_STATE_COPY_DEST {
                            // SAFETY: 纹理在未提交录制器存活期间销毁，按墓碑权威状态发出转换。
                            unsafe {
                                emit_transition(
                                    &cmd_list,
                                    &dst_res,
                                    *state,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                );
                            }
                            *state = D3D12_RESOURCE_STATE_COPY_DEST;
                        }
                    } else {
                        continue;
                    }
                    let src_loc = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::ManuallyDrop::new(Some(src_res)),
                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            PlacedFootprint: footprint,
                        },
                    };
                    let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::ManuallyDrop::new(Some(dst_res)),
                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            SubresourceIndex: dst_subresource,
                        },
                    };
                    // SAFETY: `footprint` 行跨度按 256 对齐、偏移按 512 对齐，目标坐标在子资源范围内。
                    unsafe {
                        cmd_list.CopyTextureRegion(
                            &dst_loc,
                            dst_origin.x,
                            dst_origin.y,
                            dst_origin.z,
                            &src_loc,
                            None,
                        );
                    }
                    drop(std::mem::ManuallyDrop::into_inner(src_loc.pResource));
                    drop(std::mem::ManuallyDrop::into_inner(dst_loc.pResource));
                }
            }
        }

        // SAFETY: 结束录制并立即执行上传命令列表，同时将暂存块挂入围栏延迟回收队列。
        unsafe {
            cmd_list
                .Close()
                .map_err(|e| map_win32_error("CommandList::Close(uploads)", e))?;
            let lists: [Option<ID3D12CommandList>; 1] =
                [Some(cmd_list.cast().expect("cmd list cast"))];
            self.inner.queue.ExecuteCommandLists(&lists);
            st.last_submitted_fence = st.last_submitted_fence.wrapping_add(1);
            let fv = st.last_submitted_fence;
            self.inner
                .queue
                .Signal(&self.inner.fence, fv)
                .map_err(|e| map_win32_error("CommandQueue::Signal(uploads)", e))?;
            st.cmd_allocator_pool.push((fv, alloc));
            st.retired.push_back(RetiredEntry {
                retire_after_fence: fv,
                resources: Vec::new(),
                pipelines: Vec::new(),
                mapped_chunks: chunks,
                cbv_srv_range: None,
                rtv_slot: None,
                dsv_slot: None,
                sampler_slot: None,
            });
        }
        Ok(())
    }

    pub(crate) fn write_buffer_impl(
        &self,
        buffer: BufferId,
        offset: u64,
        data: &[u8],
    ) -> Result<(), GpuError> {
        let (dst_res, logical_size, usage) = {
            let st = self.inner.state.lock().expect("dx12 state lock");
            let Some(buf) = st.buffers.get(&buffer.raw()) else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("unknown buffer id {}", buffer.raw()),
                });
            };
            (buf.resource.clone(), buf.logical_size, buf.usage)
        };
        if !usage.contains(BufferUsages::COPY_DST) {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("write_buffer target buffer lacks COPY_DST usage"),
            });
        }
        if !offset.is_multiple_of(4) || !data.len().is_multiple_of(4) {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "write_buffer offset ({offset}) and len ({}) must be 4-byte aligned",
                    data.len()
                ),
            });
        }
        let end =
            offset
                .checked_add(data.len() as u64)
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: String::from("write_buffer offset + len overflow"),
                })?;
        if end > logical_size {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "write_buffer range {offset}..{end} exceeds buffer size {logical_size}"
                ),
            });
        }
        if data.is_empty() {
            return Ok(());
        }

        let mut pending = self
            .inner
            .pending_uploads
            .lock()
            .expect("pending uploads lock");
        let (src_res, src_offset, dst_slice) =
            pending.alloc_staging(&self.inner.device, 16, data.len() as u64)?;
        dst_slice.copy_from_slice(data);
        pending.ops.push(PendingUploadOp::Buffer {
            src_res,
            src_offset,
            dst_id: buffer,
            dst_res,
            dst_offset: offset,
            size: data.len() as u64,
        });
        Ok(())
    }

    pub(crate) fn stage_upload_slice_impl(
        &self,
        alignment: u64,
        data: &[u8],
    ) -> Result<UploadRingSlice, GpuError> {
        if alignment == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("upload slice alignment must be non-zero"),
            });
        }
        let copy_align = 4u64;
        let g = gcd_u64(alignment, copy_align);
        let step_align =
            alignment
                .checked_mul(copy_align / g)
                .ok_or_else(|| GpuError::OutOfMemory {
                    message: String::from("upload ring alignment overflow"),
                })?;
        let size = data.len() as u64;
        let advance = size
            .checked_next_multiple_of(copy_align)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("upload slice size alignment overflow"),
            })?
            .max(copy_align);

        let completed = self.completed_fence_value();
        let mut ring = self.inner.upload_ring.lock().expect("upload ring lock");

        let offset = ring
            .active_cursor
            .checked_next_multiple_of(step_align)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("upload ring cursor alignment overflow"),
            })?;
        let end = offset
            .checked_add(advance)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("upload ring offset overflow"),
            })?;

        let fits_active = ring
            .active_chunk
            .as_ref()
            .is_some_and(|c| end <= c.capacity);

        let (buf_id, write_offset) = if !fits_active || ring.active_id.is_none() {
            let needed = advance
                .max(64 * 1024)
                .checked_next_power_of_two()
                .ok_or_else(|| GpuError::OutOfMemory {
                    message: String::from("upload ring capacity overflow"),
                })?;
            let mut new_chunk = if completed != u64::MAX
                && let Some(pos) = ring
                    .recyclable_chunks
                    .iter()
                    .position(|(fv, c)| *fv <= completed && c.capacity >= needed)
            {
                let (_, mut reused) = ring.recyclable_chunks.swap_remove(pos);
                reused.cursor = 0;
                reused
            } else {
                MappedUploadChunk::new(&self.inner.device, needed)?
            };
            new_chunk.cursor = advance;

            let raw = self.alloc_raw_id();
            let new_id = BufferId::from_raw(raw).expect("non-zero id");
            let usage = BufferUsages::UNIFORM
                | BufferUsages::VERTEX
                | BufferUsages::INDEX
                | BufferUsages::STORAGE
                | BufferUsages::COPY_SRC;
            {
                let mut st = self.inner.state.lock().expect("dx12 state lock");
                st.buffers.insert(
                    raw,
                    Dx12Buffer {
                        resource: new_chunk.resource.clone(),
                        gpu_va: new_chunk.gpu_va,
                        logical_size: new_chunk.capacity,
                        allocated_size: new_chunk.capacity,
                        usage,
                        state: D3D12_RESOURCE_STATE_GENERIC_READ,
                        is_fixed_state: true,
                        is_internal_upload_ring: true,
                    },
                );
            }
            if let Some(old_id) = ring.active_id.replace(new_id) {
                ring.retired_ids.push(old_id);
            }
            if let Some(old_chunk) = ring.active_chunk.replace(new_chunk) {
                ring.retired_chunks.push(old_chunk);
            }
            ring.active_cursor = advance;
            (new_id, 0)
        } else {
            let id = ring.active_id.expect("active id present");
            ring.active_cursor = end;
            (id, offset)
        };

        if let Some(ref mut chunk) = ring.active_chunk {
            chunk.write_aligned(write_offset, data, advance);
        }

        Ok(UploadRingSlice {
            buffer: buf_id,
            offset: write_offset,
            size,
        })
    }

    pub(crate) fn reset_upload_ring_impl(&self) {
        let mut ring = self.inner.upload_ring.lock().expect("upload ring lock");
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let fv = st.last_submitted_fence;
        let has_unsubmitted = st.active_unsubmitted_recorders > 0;

        for old_id in ring.retired_ids.drain(..) {
            st.buffers.remove(&old_id.raw());
        }
        let mut deferred_chunks = Vec::new();
        while let Some(old_chunk) = ring.retired_chunks.pop() {
            if has_unsubmitted {
                deferred_chunks.push(old_chunk);
            } else {
                ring.recyclable_chunks.push((fv, old_chunk));
            }
        }
        if ring.active_cursor > 0 {
            if let Some(old_id) = ring.active_id.take() {
                st.buffers.remove(&old_id.raw());
            }
            if let Some(old_chunk) = ring.active_chunk.take() {
                if has_unsubmitted {
                    deferred_chunks.push(old_chunk);
                } else {
                    ring.recyclable_chunks.push((fv, old_chunk));
                }
            }
            ring.active_cursor = 0;
        }
        // 存在未提交录制器/命令缓冲时禁止立即将持久映射块放回可复写池，经延迟回收在最终提交完成后安全释放。
        if !deferred_chunks.is_empty() {
            st.retire_or_defer(RetiredEntry {
                mapped_chunks: deferred_chunks,
                ..Default::default()
            });
        }
    }

    pub(crate) fn write_texture_region_impl(
        &self,
        dst: TextureCopyOrigin,
        data: &[u8],
        layout: TextureDataLayout,
        extent: Extent3d,
    ) -> Result<(), GpuError> {
        let (dst_res, dim, tex_size, mip_count, format, usage) = {
            let st = self.inner.state.lock().expect("dx12 state lock");
            let Some(tex) = st.textures.get(&dst.texture.raw()) else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("unknown texture id {}", dst.texture.raw()),
                });
            };
            (
                tex.resource().clone(),
                tex.dimension,
                tex.size,
                tex.mip_level_count,
                tex.format,
                tex.usage,
            )
        };

        if !usage.contains(TextureUsages::COPY_DST) {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("write_texture_region target lacks COPY_DST usage"),
            });
        }
        if format.is_depth() {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("write_texture_region does not support depth formats"),
            });
        }
        if dst.mip_level >= mip_count {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "write_texture_region mip_level {} >= mip_level_count {mip_count}",
                    dst.mip_level
                ),
            });
        }
        if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
            return Ok(());
        }
        let mip_size = mip_extent(tex_size, dim, dst.mip_level);
        if dst
            .origin
            .x
            .checked_add(extent.width)
            .is_none_or(|e| e > mip_size.width)
            || dst
                .origin
                .y
                .checked_add(extent.height)
                .is_none_or(|e| e > mip_size.height)
            || dst
                .origin
                .z
                .checked_add(extent.depth_or_array_layers)
                .is_none_or(|e| e > mip_size.depth_or_array_layers)
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "write_texture_region {:?}+{:?} exceeds mip bounds {:?}",
                    dst.origin, extent, mip_size
                ),
            });
        }

        let bpp = format.bytes_per_pixel();
        let row_bytes =
            extent
                .width
                .checked_mul(bpp)
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: String::from("write_texture_region row bytes overflow"),
                })?;
        if layout.bytes_per_row < row_bytes {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "write_texture_region bytes_per_row {} < tight row size {row_bytes}",
                    layout.bytes_per_row
                ),
            });
        }
        if extent.depth_or_array_layers > 1 && layout.rows_per_image.is_none() {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "write_texture_region for 3D textures requires explicit rows_per_image",
                ),
            });
        }
        let rows_per_image = layout.rows_per_image.unwrap_or(extent.height);
        if rows_per_image < extent.height {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "write_texture_region rows_per_image {rows_per_image} < extent.height {}",
                    extent.height
                ),
            });
        }

        let src_start =
            usize::try_from(layout.offset).map_err(|_| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region offset overflow"),
            })?;
        let slice_stride = (rows_per_image as usize)
            .checked_mul(layout.bytes_per_row as usize)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region slice stride overflow"),
            })?;
        let last_z_offset = (extent.depth_or_array_layers as usize - 1)
            .checked_mul(slice_stride)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region depth offset overflow"),
            })?;
        let last_row_offset = (extent.height as usize - 1)
            .checked_mul(layout.bytes_per_row as usize)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region row offset overflow"),
            })?;
        let min_src_end = src_start
            .checked_add(last_z_offset)
            .and_then(|v| v.checked_add(last_row_offset))
            .and_then(|v| v.checked_add(row_bytes as usize))
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region source byte length overflow"),
            })?;
        if min_src_end > data.len() {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "write_texture_region source slice len {} < required {min_src_end}",
                    data.len()
                ),
            });
        }

        let aligned_pitch = row_bytes
            .checked_next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("D3D12 texture row pitch alignment overflow"),
            })?;
        let dst_slice_bytes = (aligned_pitch as u64)
            .checked_mul(u64::from(extent.height))
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("D3D12 texture slice size overflow"),
            })?;
        let total_staging = dst_slice_bytes
            .checked_mul(u64::from(extent.depth_or_array_layers))
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("D3D12 texture total staging size overflow"),
            })?;

        let mut pending = self
            .inner
            .pending_uploads
            .lock()
            .expect("pending uploads lock");
        let (src_res, src_offset, dst_buf) = pending.alloc_staging(
            &self.inner.device,
            u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT),
            total_staging,
        )?;
        for z in 0..extent.depth_or_array_layers as usize {
            for y in 0..extent.height as usize {
                let s_off = src_start + z * slice_stride + y * (layout.bytes_per_row as usize);
                let d_off = z * (dst_slice_bytes as usize) + y * (aligned_pitch as usize);
                dst_buf[d_off..d_off + row_bytes as usize]
                    .copy_from_slice(&data[s_off..s_off + row_bytes as usize]);
                let pad_end = d_off + aligned_pitch as usize;
                if d_off + (row_bytes as usize) < pad_end {
                    dst_buf[d_off + row_bytes as usize..pad_end].fill(0);
                }
            }
        }

        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: src_offset,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: to_dxgi_view_format(format),
                Width: extent.width,
                Height: extent.height,
                Depth: extent.depth_or_array_layers,
                RowPitch: aligned_pitch,
            },
        };
        pending.ops.push(PendingUploadOp::Texture {
            src_res,
            footprint,
            dst_id: dst.texture,
            dst_res,
            dst_subresource: dst.mip_level,
            dst_origin: dst.origin,
        });
        Ok(())
    }

    pub(crate) fn readback_texture_impl(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError> {
        if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("readback_texture extent must be non-zero"),
            });
        }
        if extent.depth_or_array_layers != 1 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("readback_texture requires depth_or_array_layers == 1"),
            });
        }
        if format.is_depth() {
            return Err(GpuError::UnsupportedFormat { format });
        }

        let _submit_guard = self
            .inner
            .queue_submit_lock
            .lock()
            .expect("queue submit lock");
        self.flush_pending_uploads_locked()?;

        let (src_res, src_state, tex_size, tex_fmt, tex_usage) = {
            let st = self.inner.state.lock().expect("dx12 state lock");
            let Some(tex) = st.textures.get(&texture.raw()) else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("unknown texture id {}", texture.raw()),
                });
            };
            (
                tex.resource().clone(),
                tex.state,
                tex.size,
                tex.format,
                tex.usage,
            )
        };
        if !tex_usage.contains(TextureUsages::COPY_SRC) {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("readback_texture target lacks COPY_SRC usage"),
            });
        }
        if tex_fmt != format {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "readback_texture format {format:?} does not match texture format {tex_fmt:?}"
                ),
            });
        }
        if extent.width > tex_size.width || extent.height > tex_size.height {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("readback_texture extent exceeds texture dimensions"),
            });
        }

        let row_bytes = extent
            .width
            .checked_mul(format.bytes_per_pixel())
            .ok_or_else(|| GpuError::ReadbackFailed {
                message: String::from("readback row bytes overflow"),
            })?;
        let bytes_per_row = row_bytes
            .checked_next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT)
            .ok_or_else(|| GpuError::ReadbackFailed {
                message: String::from("readback row pitch alignment overflow"),
            })?;
        let total_bytes = u64::from(bytes_per_row)
            .checked_mul(u64::from(extent.height))
            .ok_or_else(|| GpuError::ReadbackFailed {
                message: String::from("readback buffer size overflow"),
            })?;

        let readback_heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let readback_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: total_bytes.max(4),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        let mut rb_res: Option<ID3D12Resource> = None;
        // SAFETY: 创建临时 READBACK 缓冲区用于单次纹理同步读回。
        unsafe {
            self.inner
                .device
                .CreateCommittedResource(
                    &readback_heap,
                    D3D12_HEAP_FLAG_NONE,
                    &readback_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut rb_res,
                )
                .map_err(|e| map_win32_error("CreateCommittedResource(readback)", e))?;
        }
        let rb_res = rb_res.ok_or_else(|| GpuError::ReadbackFailed {
            message: String::from("CreateCommittedResource returned null readback buffer"),
        })?;

        let completed = self.completed_fence_value();
        let alloc = {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.poll_retirements(completed);
            st.acquire_command_allocator(&self.inner.device, completed)?
        };
        // SAFETY: 录制纹理到 READBACK 缓冲的拷贝命令并同步等待围栏完成。
        let target_fence = unsafe {
            let cmd_list: ID3D12GraphicsCommandList = self
                .inner
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .map_err(|e| map_win32_error("CreateCommandList(readback)", e))?;
            if src_state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                emit_transition(
                    &cmd_list,
                    &src_res,
                    src_state,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                );
            }
            let src_loc = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(src_res.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(rb_res.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: to_dxgi_view_format(format),
                            Width: extent.width,
                            Height: extent.height,
                            Depth: 1,
                            RowPitch: bytes_per_row,
                        },
                    },
                },
            };
            let src_box = D3D12_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: extent.width,
                bottom: extent.height,
                back: 1,
            };
            cmd_list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, Some(&src_box));
            drop(std::mem::ManuallyDrop::into_inner(src_loc.pResource));
            drop(std::mem::ManuallyDrop::into_inner(dst_loc.pResource));

            if src_state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                emit_transition(
                    &cmd_list,
                    &src_res,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    src_state,
                );
            }
            cmd_list
                .Close()
                .map_err(|e| map_win32_error("CommandList::Close(readback)", e))?;
            let lists: [Option<ID3D12CommandList>; 1] =
                [Some(cmd_list.cast().expect("cmd list cast"))];
            self.inner.queue.ExecuteCommandLists(&lists);

            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.last_submitted_fence = st.last_submitted_fence.wrapping_add(1);
            let fv = st.last_submitted_fence;
            self.inner
                .queue
                .Signal(&self.inner.fence, fv)
                .map_err(|e| map_win32_error("CommandQueue::Signal(readback)", e))?;
            st.cmd_allocator_pool.push((fv, alloc));
            fv
        };

        let wait_res = self.wait_fence_value_locked(target_fence, 10_000);
        match wait_res {
            Ok(true) => {}
            Ok(false) => {
                // 超时时 GPU 拷贝仍在执行，必须将 `rb_res` 与 `src_res` 挂入延迟回收队列杜绝 UAF。
                let mut st = self.inner.state.lock().expect("dx12 state lock");
                st.retired.push_back(RetiredEntry {
                    retire_after_fence: target_fence,
                    resources: vec![rb_res, src_res],
                    pipelines: Vec::new(),
                    mapped_chunks: Vec::new(),
                    cbv_srv_range: None,
                    rtv_slot: None,
                    dsv_slot: None,
                    sampler_slot: None,
                });
                return Err(GpuError::ReadbackFailed {
                    message: String::from("readback GPU fence timed out after 10000 ms"),
                });
            }
            Err(err) => {
                let mut st = self.inner.state.lock().expect("dx12 state lock");
                st.retired.push_back(RetiredEntry {
                    retire_after_fence: target_fence,
                    resources: vec![rb_res, src_res],
                    pipelines: Vec::new(),
                    mapped_chunks: Vec::new(),
                    cbv_srv_range: None,
                    rtv_slot: None,
                    dsv_slot: None,
                    sampler_slot: None,
                });
                return Err(err);
            }
        }

        let mut bytes = vec![0u8; total_bytes as usize];
        // SAFETY: 围栏已完成，映射 READBACK 缓冲只读拷贝后解除映射。
        unsafe {
            let mut ptr = ptr::null_mut();
            let read_range = D3D12_RANGE {
                Begin: 0,
                End: total_bytes as usize,
            };
            rb_res
                .Map(0, Some(&read_range), Some(&mut ptr))
                .map_err(|e| map_win32_error("Map(readback)", e))?;
            ptr::copy_nonoverlapping(ptr.cast::<u8>(), bytes.as_mut_ptr(), bytes.len());
            let empty_written = D3D12_RANGE { Begin: 0, End: 0 };
            rb_res.Unmap(0, Some(&empty_written));
        }

        Ok(ReadbackPixels {
            bytes,
            bytes_per_row,
            width: extent.width,
            height: extent.height,
            format,
        })
    }

    pub(crate) fn signal_and_wait_fence_impl(&self, timeout_ms: u32) -> Result<bool, GpuError> {
        let _submit_guard = self
            .inner
            .queue_submit_lock
            .lock()
            .expect("queue submit lock");
        self.flush_pending_uploads_locked()?;

        let target = {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.last_submitted_fence = st.last_submitted_fence.wrapping_add(1);
            st.last_submitted_fence
        };
        // SAFETY: 向主队列发射单调围栏值并在 `timeout_ms` 上限内循环验证完成值。
        unsafe {
            self.inner
                .queue
                .Signal(&self.inner.fence, target)
                .map_err(|e| map_win32_error("CommandQueue::Signal", e))?;
        }
        let arrived = self.wait_fence_value_locked(target, timeout_ms)?;
        if arrived {
            let completed = self.completed_fence_value();
            if completed != u64::MAX {
                let mut st = self.inner.state.lock().expect("dx12 state lock");
                st.poll_retirements(completed);
            }
        }
        Ok(arrived)
    }

    /// 返回主命令队列最近一次提交（含上传、绘制、屏障与围栏信号）的单调围栏号。
    #[must_use]
    pub fn last_submitted_fence(&self) -> u64 {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .last_submitted_fence
    }

    /// 在 `timeout_ms` 上限内等待主命令队列执行至指定围栏号 `target`（不额外发射队列信号），
    /// 到达后顺带回收已完成围栏前的延迟释放资源（供 WARP 限深节拍使用）。
    pub fn wait_fence(&self, target: u64, timeout_ms: u32) -> Result<bool, GpuError> {
        if target == 0 {
            return Ok(true);
        }
        let completed = self.completed_fence_value();
        if completed == u64::MAX {
            return Err(GpuError::DeviceLost {
                message: String::from(
                    "ID3D12Fence::GetCompletedValue returned u64::MAX (device removed)",
                ),
            });
        }
        if completed >= target {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.poll_retirements(completed);
            return Ok(true);
        }
        let _submit_guard = self
            .inner
            .queue_submit_lock
            .lock()
            .expect("queue submit lock");
        let arrived = self.wait_fence_value_locked(target, timeout_ms)?;
        if arrived {
            let done = self.completed_fence_value();
            if done != u64::MAX {
                let mut st = self.inner.state.lock().expect("dx12 state lock");
                st.poll_retirements(done);
            }
        }
        Ok(arrived)
    }

    /// 当底层 D3D12 硬件设备仍存活时执行无 panic 队列排空（用于解绑 DirectComposition 视觉或销毁交换链之前）。
    pub fn drain_gpu_queue(&self, timeout_ms: u32) {
        if self.is_hardware_device_alive() {
            self.drain_queue_for_drop(timeout_ms);
        }
    }

    /// 面向 `Drop` 路径的无 panic 队列排空：不依赖待上传刷新、不 `.expect` 互斥锁，
    /// 直接向主命令队列发射围栏并在 `timeout_ms` 上限内等待完成并回收已退休资源。
    pub(crate) fn drain_queue_for_drop(&self, timeout_ms: u32) {
        let Ok(_submit_guard) = self.inner.queue_submit_lock.lock() else {
            return;
        };
        let target = {
            let Ok(mut st) = self.inner.state.lock() else {
                return;
            };
            st.last_submitted_fence = st.last_submitted_fence.wrapping_add(1);
            st.last_submitted_fence
        };
        // SAFETY: 持有 `queue_submit_lock` 串行化队列信号；`queue` 与 `fence` 同属本活跃设备。
        let signaled = unsafe { self.inner.queue.Signal(&self.inner.fence, target) }.is_ok();
        if !signaled {
            return;
        }
        if matches!(self.wait_fence_value_locked(target, timeout_ms), Ok(true)) {
            let completed = self.completed_fence_value();
            if completed != u64::MAX
                && let Ok(mut st) = self.inner.state.lock()
            {
                st.poll_retirements(completed);
            }
        }
    }

    /// 登记外部纹理并绑定当前设备内的 [`TextureViewId`]（供 `sdf_image` 与 `SurfaceLease` 直接采样）。
    pub fn register_external_texture_view(
        &self,
        desc: ExternalTextureDesc,
        view: TextureViewId,
    ) -> Result<ExternalTextureHandle, GpuError> {
        if desc.width == 0 || desc.height == 0 {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from("external texture dimensions must be non-zero"),
            });
        }
        if let Some(crop) = desc.source_crop {
            let x_ok = crop
                .x
                .checked_add(crop.width)
                .is_some_and(|end| crop.width > 0 && end <= desc.width);
            let y_ok = crop
                .y
                .checked_add(crop.height)
                .is_some_and(|end| crop.height > 0 && end <= desc.height);
            if !(x_ok && y_ok) {
                return Err(GpuError::ExternalSurfaceInvalid {
                    message: String::from("external texture source_crop is empty or out of bounds"),
                });
            }
        }
        let raw = self.alloc_raw_id();
        let handle =
            ExternalTextureHandle::new(raw, 1, self.inner.epoch).expect("non-zero external id");
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let Some(v) = st.texture_views.get(&view.raw()) else {
            return Err(GpuError::InvalidDescriptor {
                message: format!("unknown texture view id {}", view.raw()),
            });
        };
        if v.dimension != TextureDimension::D2 {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from("external texture must be 2D"),
            });
        }
        if !v.usage.contains(TextureUsages::TEXTURE_BINDING) {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from("external texture missing TEXTURE_BINDING usage"),
            });
        }
        if v.size.width != desc.width || v.size.height != desc.height || v.format != desc.format {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from(
                    "external texture descriptor dimensions or format do not match backing texture",
                ),
            });
        }
        let Some(tex) = st.textures.get(&v.texture_id.raw()) else {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: format!(
                    "backing texture {} for external texture view has been destroyed",
                    v.texture_id.raw()
                ),
            });
        };
        if tex.heap_class.is_some() {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from(
                    "transient placed-heap texture cannot be registered as an external texture",
                ),
            });
        }
        st.external_textures.insert(
            raw,
            Dx12ExternalTexture {
                handle,
                desc,
                view: Some(view),
                adopted_texture: None,
            },
        );
        Ok(handle)
    }

    /// 校验外部纹理句柄仍属于当前设备纪元且底层视图存活，返回 `(TextureViewId, ExternalTextureDesc)`。
    pub fn external_texture_view(
        &self,
        handle: ExternalTextureHandle,
    ) -> Result<(TextureViewId, ExternalTextureDesc), GpuError> {
        if handle.epoch() != self.inner.epoch {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: format!("external texture epoch mismatch ({})", handle.epoch().get()),
            });
        }
        let st = self.inner.state.lock().expect("dx12 state lock");
        let entry = st
            .external_textures
            .get(&handle.id())
            .filter(|e| e.handle == handle)
            .ok_or_else(|| GpuError::ExternalSurfaceInvalid {
                message: format!(
                    "external texture {} is unregistered or unbound",
                    handle.id()
                ),
            })?;
        let view = entry
            .view
            .filter(|v| {
                st.texture_views
                    .get(&v.raw())
                    .is_some_and(|tv| st.textures.contains_key(&tv.texture_id.raw()))
            })
            .ok_or_else(|| GpuError::ExternalSurfaceInvalid {
                message: format!(
                    "external texture {} is unregistered or unbound",
                    handle.id()
                ),
            })?;
        Ok((view, entry.desc))
    }

    /// 按截止时间循环等待 `ID3D12Fence::GetCompletedValue() >= target`。
    ///
    /// 复用单个自动重置事件时，前一次超时遗留的 `SetEventOnCompletion` 可能稍后触发陈旧信号；
    /// 通过每次唤醒后复核 `GetCompletedValue() >= target` 彻底消除虚假完成与 GPU UAF，
    /// 并在 `timeout_ms == 0` 时仅纯轮询而不注册新的事件回调。
    pub(crate) fn wait_fence_value_locked(
        &self,
        target: u64,
        timeout_ms: u32,
    ) -> Result<bool, GpuError> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        loop {
            let completed = self.completed_fence_value();
            if completed == u64::MAX {
                return Err(GpuError::DeviceLost {
                    message: String::from(
                        "ID3D12Fence::GetCompletedValue returned u64::MAX (device removed)",
                    ),
                });
            }
            if completed >= target {
                return Ok(true);
            }
            if timeout_ms == 0 {
                return Ok(false);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            let wait_ms = remaining.as_millis().min(u128::from(u32::MAX - 1)) as u32;
            // SAFETY: `fence_event` 由设备唯一持有且当前处于 `queue_submit_lock` 串行保护下。
            let wait = unsafe {
                self.inner
                    .fence
                    .SetEventOnCompletion(target, self.inner.fence_event.0)
                    .map_err(|e| map_win32_error("ID3D12Fence::SetEventOnCompletion", e))?;
                WaitForSingleObject(self.inner.fence_event.0, wait_ms)
            };
            if wait == WAIT_OBJECT_0 {
                continue;
            }
            if wait == WAIT_TIMEOUT {
                let final_completed = self.completed_fence_value();
                if final_completed == u64::MAX {
                    return Err(GpuError::DeviceLost {
                        message: String::from(
                            "ID3D12Fence::GetCompletedValue returned u64::MAX (device removed)",
                        ),
                    });
                }
                return Ok(final_completed >= target);
            }
            return Err(GpuError::FenceFailed {
                message: format!("WaitForSingleObject returned 0x{:08x}", wait.0),
            });
        }
    }
}

pub(crate) fn transition_barrier(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: std::mem::ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

pub(crate) fn drop_transition_barrier(mut barrier: D3D12_RESOURCE_BARRIER) {
    // SAFETY: 仅对由 `transition_barrier` 构造的 `TRANSITION` 屏障手动释放内部 COM 引用计数。
    unsafe {
        if barrier.Type == D3D12_RESOURCE_BARRIER_TYPE_TRANSITION {
            let tr = std::mem::ManuallyDrop::take(&mut barrier.Anonymous.Transition);
            drop(std::mem::ManuallyDrop::into_inner(tr.pResource));
        }
    }
}

/// 向打开态命令列表发射单条状态转换屏障并立即归还内部 COM 引用计数。
///
/// # Safety
/// 调用方须保证 `list` 处于打开录制状态且 `before` 与该资源的当前状态一致。
pub(crate) unsafe fn emit_transition(
    list: &ID3D12GraphicsCommandList,
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) {
    let barriers = [transition_barrier(resource, before, after)];
    // SAFETY: 调用方已满足命令列表打开与资源状态前条件。
    unsafe { list.ResourceBarrier(&barriers) };
    for b in barriers {
        drop_transition_barrier(b);
    }
}

pub(crate) fn validate_texture_descriptor(
    desc: &TextureDescriptor<'_>,
    caps: &BackendCapabilities,
) -> Result<(), GpuError> {
    if desc.size.width == 0
        || desc.size.height == 0
        || desc.size.depth_or_array_layers == 0
        || desc.mip_level_count == 0
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("texture dimensions and mip_level_count must be non-zero"),
        });
    }
    if desc.sample_count != 1 {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "unsupported sample_count {} (only 1 supported)",
                desc.sample_count
            ),
        });
    }
    if desc.usage == TextureUsages::EMPTY {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("texture usage must be non-empty"),
        });
    }
    match desc.dimension {
        TextureDimension::D2 => {
            if desc.size.width > caps.max_texture_dimension_2d
                || desc.size.height > caps.max_texture_dimension_2d
                || desc.size.depth_or_array_layers != 1
            {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "2D texture size {:?} exceeds D3D12 single-layer limits",
                        desc.size
                    ),
                });
            }
        }
        TextureDimension::D3 => {
            if desc.size.width > caps.max_texture_dimension_3d
                || desc.size.height > caps.max_texture_dimension_3d
                || desc.size.depth_or_array_layers > caps.max_texture_dimension_3d
            {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("3D texture size {:?} exceeds D3D12 limits", desc.size),
                });
            }
            if desc.format.is_depth() {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from("3D textures cannot use depth formats"),
                });
            }
        }
    }
    if desc.format.is_depth() && desc.usage.contains(TextureUsages::STORAGE_BINDING) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("depth textures cannot enable STORAGE_BINDING"),
        });
    }
    let max_dim = match desc.dimension {
        TextureDimension::D2 => desc.size.width.max(desc.size.height),
        TextureDimension::D3 => desc
            .size
            .width
            .max(desc.size.height)
            .max(desc.size.depth_or_array_layers),
    };
    let max_mips = 32 - max_dim.leading_zeros();
    if desc.mip_level_count > max_mips {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "mip_level_count {} exceeds max {max_mips} for {:?}",
                desc.mip_level_count, desc.size
            ),
        });
    }
    Ok(())
}

pub(crate) fn mip_extent(size: Extent3d, dim: TextureDimension, mip_level: u32) -> Extent3d {
    let shift = mip_level.min(31);
    Extent3d {
        width: (size.width >> shift).max(1),
        height: (size.height >> shift).max(1),
        depth_or_array_layers: match dim {
            TextureDimension::D2 => size.depth_or_array_layers,
            TextureDimension::D3 => (size.depth_or_array_layers >> shift).max(1),
        },
    }
}

const fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

//! `Dx12Device` 同步缓冲区读回实现（供计算剔除结果验证与诊断读回使用）。

use std::ptr;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_READBACK, D3D12_RANGE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandList, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;
use zenui_gpu::{BufferId, BufferUsages, GpuError};

use crate::conv::map_win32_error;
use crate::device::{Dx12Device, RetiredEntry};
use crate::device_transfer::emit_transition;

impl Dx12Device {
    pub(crate) fn readback_buffer_impl(
        &self,
        buffer: BufferId,
        offset: u64,
        size: u64,
    ) -> Result<Vec<u8>, GpuError> {
        let _submit_guard = self
            .inner
            .queue_submit_lock
            .lock()
            .expect("queue submit lock");
        self.flush_pending_uploads_locked()?;

        let (src_res, src_state, is_fixed) = {
            let st = self.inner.state.lock().expect("dx12 state lock");
            let Some(buf) = st.buffers.get(&buffer.raw()) else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("unknown buffer id {}", buffer.raw()),
                });
            };
            if !buf.usage.contains(BufferUsages::COPY_SRC) {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from("readback buffer lacks COPY_SRC usage"),
                });
            }
            if !offset.is_multiple_of(4) || !size.is_multiple_of(4) {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "readback_buffer offset ({offset}) and size ({size}) must be 4-byte aligned"
                    ),
                });
            }
            if offset
                .checked_add(size)
                .is_none_or(|e| e > buf.logical_size)
            {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "readback_buffer slice {offset}..+{size} out of bounds for {}",
                        buf.logical_size
                    ),
                });
            }
            (buf.resource.clone(), buf.state, buf.is_fixed_state)
        };
        let byte_len = usize::try_from(size).map_err(|_| GpuError::InvalidDescriptor {
            message: format!("readback_buffer size {size} exceeds usize"),
        })?;
        if byte_len == 0 {
            return Ok(Vec::new());
        }

        let heap_props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let rb_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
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
            ..Default::default()
        };
        let mut rb_res: Option<ID3D12Resource> = None;
        // SAFETY: 创建临时 READBACK 缓冲用于同步拷贝计算/存储缓冲内容。
        unsafe {
            self.inner
                .device
                .CreateCommittedResource(
                    &heap_props,
                    D3D12_HEAP_FLAG_NONE,
                    &rb_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut rb_res,
                )
                .map_err(|e| map_win32_error("CreateCommittedResource(readback_buffer)", e))?;
        }
        let rb_res = rb_res.ok_or_else(|| GpuError::OutOfMemory {
            message: String::from("null readback buffer"),
        })?;

        let completed = self.completed_fence_value();
        let alloc = {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.poll_retirements(completed);
            st.acquire_command_allocator(&self.inner.device, completed)?
        };
        // SAFETY: 录制 `CopyBufferRegion` 并以围栏同步等待 GPU 拷贝完成。
        let target_fence = unsafe {
            let cmd_list: ID3D12GraphicsCommandList = self
                .inner
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .map_err(|e| map_win32_error("CreateCommandList(readback_buffer)", e))?;
            let need_trans = !is_fixed && src_state != D3D12_RESOURCE_STATE_COPY_SOURCE;
            if need_trans {
                emit_transition(
                    &cmd_list,
                    &src_res,
                    src_state,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                );
            }
            cmd_list.CopyBufferRegion(&rb_res, 0, &src_res, offset, size);
            if need_trans {
                emit_transition(
                    &cmd_list,
                    &src_res,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    src_state,
                );
            }
            cmd_list
                .Close()
                .map_err(|e| map_win32_error("CommandList::Close(readback_buffer)", e))?;
            let lists: [Option<ID3D12CommandList>; 1] =
                [Some(cmd_list.cast().expect("cmd list cast"))];
            self.inner.queue.ExecuteCommandLists(&lists);
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.last_submitted_fence = st.last_submitted_fence.wrapping_add(1);
            let fv = st.last_submitted_fence;
            if let Err(e) = self.inner.queue.Signal(&self.inner.fence, fv) {
                st.cmd_allocator_pool.push((fv, alloc));
                st.retired.push_back(RetiredEntry {
                    retire_after_fence: fv,
                    resources: vec![rb_res, src_res],
                    pipelines: Vec::new(),
                    mapped_chunks: Vec::new(),
                    cbv_srv_range: None,
                    rtv_slot: None,
                    dsv_slot: None,
                    sampler_slot: None,
                });
                return Err(map_win32_error("CommandQueue::Signal(readback_buffer)", e));
            }
            st.cmd_allocator_pool.push((fv, alloc));
            fv
        };

        match self.wait_fence_value_locked(target_fence, 10_000) {
            Ok(true) => {}
            Ok(false) => {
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
                    message: String::from("readback_buffer GPU fence timed out after 10000 ms"),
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

        let mut bytes = vec![0u8; byte_len];
        // SAFETY: 围栏已完成，映射只读 READBACK 缓冲拷贝字节后立即解映射。
        unsafe {
            let mut p = ptr::null_mut();
            let range = D3D12_RANGE {
                Begin: 0,
                End: byte_len,
            };
            rb_res
                .Map(0, Some(&range), Some(&mut p))
                .map_err(|e| map_win32_error("Map(readback_buffer)", e))?;
            ptr::copy_nonoverlapping(p.cast::<u8>(), bytes.as_mut_ptr(), bytes.len());
            let empty = D3D12_RANGE { Begin: 0, End: 0 };
            rb_res.Unmap(0, Some(&empty));
        }
        Ok(bytes)
    }
}

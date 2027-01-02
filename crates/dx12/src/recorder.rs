//! `Dx12CommandRecorder` 与 `Dx12CommandBuffer`：完整实现 [`CommandRecorder`] 与前置状态修补提交。
//!
//! 关键不变量：
//! - 严守通道锁闭：未结束渲染/计算通道时调用拷贝、清屏、开启新通道或 `finish` 均锁定 `InvalidDescriptor`；
//! - 延迟状态刷出：`set_pipeline` / `set_bind_slots` / `set_vertex_buffer` / `set_index_buffer` 顺序无关，
//!   在 `draw` / `draw_indexed` / `dispatch` 前按当前管线的精确 `vertex_strides` 与根签名一次性下发；
//! - 读写冲突拦截：绘制前验证全部采样纹理均不与当前渲染通道绑定的 RTV/DSV 纹理重叠；
//! - 别名首次使用守卫：Placed-Heap 瞬态纹理在首次 `Clear` / `DontCare` / `Discard` 前禁止 `LoadOp::Load`；
//! - 前置状态修补提交：`submit_on` 在单次 `ExecuteCommandLists` 内自动补齐各资源从权威 `device_state`
//!   到本命令列表 `first_state` 的精确屏障，消除乱序提交或中间 `write_*` 引发的状态漂移。

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CLEAR_FLAG_DEPTH, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_UAV,
    D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, D3D12_RESOURCE_UAV_BARRIER,
    D3D12_VIEWPORT, ID3D12CommandAllocator, ID3D12CommandList, ID3D12DescriptorHeap,
    ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
};
use windows::core::Interface;
use zenui_gpu::{
    AliasingBarrier, BindGroupId, BufferId, BufferUsages, ClearColor, CommandRecorder,
    ComputePassDescriptor, ComputePipelineId, Extent3d, GpuError, IndexFormat, LoadOp, RectU32,
    RenderDevice, RenderPassDescriptor, RenderPipelineId, ResourceBarrier, StoreOp,
    TargetOpacityClass, TextureCopyOrigin, TextureDataLayout, TextureFormat, TextureId,
    TextureViewId, ViewportRect,
};

use crate::conv::{map_win32_error, to_dxgi_index_format};
use crate::device::{BoundResourceRef, Dx12Device, DynamicUboBinding, RetiredEntry};
use crate::device_transfer::{drop_transition_barrier, emit_transition, transition_barrier};
use crate::root_sig::{CachedRootSignature, MAX_BIND_GROUPS};

const MAX_VERTEX_SLOTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TrackedResourceKind {
    Buffer(BufferId),
    Texture(TextureId),
}

pub(crate) struct TrackedState {
    pub(crate) resource: ID3D12Resource,
    pub(crate) first_state: D3D12_RESOURCE_STATES,
    pub(crate) current_state: D3D12_RESOURCE_STATES,
    pub(crate) is_fixed_state: bool,
    pub(crate) requires_aliasing_init: bool,
    pub(crate) cleared_or_discarded_aliasing: bool,
}

#[derive(Clone)]
pub(crate) struct ActiveColorAttachment {
    pub(crate) texture_id: TextureId,
    pub(crate) resource: ID3D12Resource,
    pub(crate) format: TextureFormat,
    pub(crate) store_op: StoreOp,
}

#[derive(Clone)]
pub(crate) struct ActiveDepthAttachment {
    pub(crate) texture_id: TextureId,
    pub(crate) resource: ID3D12Resource,
    pub(crate) format: TextureFormat,
    pub(crate) store_op: StoreOp,
}

pub(crate) enum ActivePass {
    None,
    Render {
        width: u32,
        height: u32,
        opacity_class: TargetOpacityClass,
        colors: Vec<ActiveColorAttachment>,
        depth: Option<ActiveDepthAttachment>,
    },
    Compute,
}

#[derive(Clone)]
pub(crate) struct BoundGfxPipeline {
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) root_sig: Arc<CachedRootSignature>,
    pub(crate) topology: D3D_PRIMITIVE_TOPOLOGY,
    pub(crate) vertex_strides: Vec<u32>,
    pub(crate) color_formats: Vec<TextureFormat>,
    pub(crate) depth_format: Option<TextureFormat>,
    pub(crate) uses_dual_source_lcd: bool,
}

#[derive(Clone)]
pub(crate) struct BoundCmpPipeline {
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) root_sig: Arc<CachedRootSignature>,
}

#[derive(Clone)]
pub(crate) struct BoundGroupSlot {
    pub(crate) layout_fingerprint: [u8; 32],
    pub(crate) table_gpu_handle: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
    pub(crate) dynamic_ubos: Vec<DynamicUboBinding>,
    pub(crate) dynamic_offsets: Vec<u32>,
    pub(crate) referenced_resources: Vec<BoundResourceRef>,
    pub(crate) sampled_textures: Vec<TextureId>,
}

#[derive(Clone)]
pub(crate) struct BoundVertexBuf {
    pub(crate) buffer_id: BufferId,
    pub(crate) resource: ID3D12Resource,
    pub(crate) gpu_va: u64,
    pub(crate) size_bytes: u32,
    pub(crate) is_fixed_state: bool,
}

#[derive(Clone)]
pub(crate) struct BoundIndexBuf {
    pub(crate) buffer_id: BufferId,
    pub(crate) resource: ID3D12Resource,
    pub(crate) gpu_va: u64,
    pub(crate) size_bytes: u32,
    pub(crate) format: IndexFormat,
    pub(crate) is_fixed_state: bool,
}

/// 原生 D3D12 已完成录制、待提交的命令缓冲。
pub struct Dx12CommandBuffer {
    /// 字段顺序不可调换：`result`（含全部 COM 命令列表/分配器/Placed 资源）先于 `device` 释放。
    result: Result<ClosedCommandPayload, GpuError>,
    tracks_unsubmitted: bool,
    device: Dx12Device,
}

impl Drop for Dx12CommandBuffer {
    fn drop(&mut self) {
        if self.tracks_unsubmitted {
            self.tracks_unsubmitted = false;
            if let Ok(mut st) = self.device.inner.state.lock() {
                st.active_unsubmitted_recorders = st.active_unsubmitted_recorders.saturating_sub(1);
                if st.active_unsubmitted_recorders == 0 {
                    let fv = st.last_submitted_fence;
                    st.flush_deferred_retirements(fv);
                }
            }
        }
    }
}

struct ClosedCommandPayload {
    /// 字段顺序不可调换：`cmd_list` 先于 `allocator` 释放。
    cmd_list: ID3D12GraphicsCommandList,
    allocator: ID3D12CommandAllocator,
    tracked: HashMap<TrackedResourceKind, TrackedState>,
    aliasing_barriers_count: u64,
    kept_alive_resources: Vec<ID3D12Resource>,
    kept_alive_pipelines: Vec<ID3D12PipelineState>,
}

impl Dx12CommandBuffer {
    pub(crate) fn submit_on(mut self, device: &Dx12Device) -> Result<(), GpuError> {
        if self.device.epoch() != device.epoch() {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "submit called with a command buffer recorded on a different Dx12Device epoch",
                ),
            });
        }
        let payload = std::mem::replace(
            &mut self.result,
            Err(GpuError::Validation {
                message: String::from("command buffer already consumed"),
            }),
        )?;
        let _submit_guard = device
            .inner
            .queue_submit_lock
            .lock()
            .expect("queue submit lock");
        device.flush_pending_uploads_locked()?;

        let completed = device.completed_fence_value();
        let mut st = device.inner.state.lock().expect("dx12 state lock");
        st.poll_retirements(completed);

        // 检查是否有资源的设备权威状态（含录制期销毁资源的墓碑状态）与本命令列表 `first_state` 不一致，
        // 以及跨提交连续 `UNORDERED_ACCESS`（需显式 UAV 屏障避免前后 `ExecuteCommandLists` 并行重叠）。
        let mut fixup_specs: Vec<(ID3D12Resource, D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATES)> =
            Vec::new();
        let mut fixup_uavs: Vec<ID3D12Resource> = Vec::new();
        for (kind, entry) in &payload.tracked {
            if entry.is_fixed_state {
                continue;
            }
            let cur_dev_state = match *kind {
                TrackedResourceKind::Buffer(id) => st
                    .buffers
                    .get(&id.raw())
                    .map(|b| b.state)
                    .or_else(|| st.destroyed_buffer_states.get(&id.raw()).copied()),
                TrackedResourceKind::Texture(id) => st
                    .textures
                    .get(&id.raw())
                    .map(|t| t.state)
                    .or_else(|| st.destroyed_texture_states.get(&id.raw()).copied()),
            };
            if let Some(dev_state) = cur_dev_state {
                if dev_state != entry.first_state {
                    fixup_specs.push((entry.resource.clone(), dev_state, entry.first_state));
                } else if dev_state == D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
                    fixup_uavs.push(entry.resource.clone());
                }
            }
        }

        let mut fixup_alloc = None;
        let mut submit_lists: Vec<Option<ID3D12CommandList>> = Vec::with_capacity(2);
        if !fixup_specs.is_empty() || !fixup_uavs.is_empty() {
            let alloc = st.acquire_command_allocator(&device.inner.device, completed)?;
            // SAFETY: 仅在命令列表成功创建后才构造并释放 `D3D12_RESOURCE_BARRIER`，杜绝错误早返泄漏 COM 引用。
            let fixup_list: ID3D12GraphicsCommandList = unsafe {
                let list: ID3D12GraphicsCommandList = device
                    .inner
                    .device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                    .map_err(|e| map_win32_error("CreateCommandList(fixup)", e))?;
                let mut barriers: Vec<D3D12_RESOURCE_BARRIER> =
                    Vec::with_capacity(fixup_specs.len() + fixup_uavs.len());
                for (res, before, after) in &fixup_specs {
                    barriers.push(transition_barrier(res, *before, *after));
                }
                for res in &fixup_uavs {
                    barriers.push(D3D12_RESOURCE_BARRIER {
                        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                        Anonymous: D3D12_RESOURCE_BARRIER_0 {
                            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                                pResource: std::mem::ManuallyDrop::new(Some(res.clone())),
                            }),
                        },
                    });
                }
                list.ResourceBarrier(&barriers);
                for mut b in barriers {
                    if b.Type == D3D12_RESOURCE_BARRIER_TYPE_UAV {
                        std::mem::ManuallyDrop::drop(&mut (*b.Anonymous.UAV).pResource);
                        std::mem::ManuallyDrop::drop(&mut b.Anonymous.UAV);
                    } else {
                        drop_transition_barrier(b);
                    }
                }
                list.Close()
                    .map_err(|e| map_win32_error("CommandList::Close(fixup)", e))?;
                list
            };
            submit_lists.push(Some(fixup_list.cast().expect("cmd list cast")));
            fixup_alloc = Some(alloc);
        }
        submit_lists.push(Some(payload.cmd_list.cast().expect("cmd list cast")));

        // SAFETY: 在 `queue_submit_lock` 串行保护下将修补列表与主命令列表作为单次 `ExecuteCommandLists` 原子提交。
        let fv = unsafe {
            device.inner.queue.ExecuteCommandLists(&submit_lists);
            st.last_submitted_fence = st.last_submitted_fence.wrapping_add(1);
            st.submit_count = st.submit_count.wrapping_add(1);
            let fv = st.last_submitted_fence;
            device
                .inner
                .queue
                .Signal(&device.inner.fence, fv)
                .map_err(|e| map_win32_error("CommandQueue::Signal(submit)", e))?;
            fv
        };

        // 同步更新全部被触及资源（含录制期已销毁墓碑）的权威状态与别名首次使用标记。
        for (kind, entry) in payload.tracked {
            match kind {
                TrackedResourceKind::Buffer(id) => {
                    if let Some(buf) = st.buffers.get_mut(&id.raw()) {
                        if !buf.is_fixed_state {
                            buf.state = entry.current_state;
                        }
                    } else if let Some(state) = st.destroyed_buffer_states.get_mut(&id.raw()) {
                        *state = entry.current_state;
                    }
                }
                TrackedResourceKind::Texture(id) => {
                    if let Some(tex) = st.textures.get_mut(&id.raw()) {
                        tex.state = entry.current_state;
                        if entry.requires_aliasing_init && !entry.cleared_or_discarded_aliasing {
                            tex.needs_aliasing_first_use = true;
                        } else if entry.cleared_or_discarded_aliasing {
                            tex.needs_aliasing_first_use = false;
                        }
                    } else if let Some(state) = st.destroyed_texture_states.get_mut(&id.raw()) {
                        *state = entry.current_state;
                    }
                }
            }
        }
        if payload.aliasing_barriers_count > 0 {
            st.transient_pool
                .record_aliasing_barriers(payload.aliasing_barriers_count);
        }
        if let Some(fa) = fixup_alloc {
            st.cmd_allocator_pool.push((fv, fa));
        }
        st.cmd_allocator_pool.push((fv, payload.allocator));
        if !payload.kept_alive_resources.is_empty() || !payload.kept_alive_pipelines.is_empty() {
            st.retired.push_back(RetiredEntry {
                retire_after_fence: fv,
                resources: payload.kept_alive_resources,
                pipelines: payload.kept_alive_pipelines,
                mapped_chunks: Vec::new(),
                cbv_srv_range: None,
                rtv_slot: None,
                dsv_slot: None,
                sampler_slot: None,
            });
        }
        if self.tracks_unsubmitted {
            self.tracks_unsubmitted = false;
            st.active_unsubmitted_recorders = st.active_unsubmitted_recorders.saturating_sub(1);
            if st.active_unsubmitted_recorders == 0 {
                st.flush_deferred_retirements(fv);
            }
        }
        Ok(())
    }
}

/// 原生 D3D12 命令录制器（实现 [`CommandRecorder`]）。
pub struct Dx12CommandRecorder {
    /// 字段顺序不可调换：`cmd_list` 先于 `allocator` 释放，全部子资源与管线引用先于末尾 `device` 释放。
    pub(crate) cmd_list: Option<ID3D12GraphicsCommandList>,
    pub(crate) allocator: Option<ID3D12CommandAllocator>,
    pub(crate) space8_gpu_handle: D3D12_GPU_DESCRIPTOR_HANDLE,
    pub(crate) sampler_heap_gpu_handle: D3D12_GPU_DESCRIPTOR_HANDLE,
    pub(crate) error: Option<GpuError>,
    pub(crate) tracked: HashMap<TrackedResourceKind, TrackedState>,
    pub(crate) aliasing_barriers_count: u64,
    pub(crate) active_pass: ActivePass,
    pub(crate) bound_gfx_pipeline: Option<BoundGfxPipeline>,
    pub(crate) bound_cmp_pipeline: Option<BoundCmpPipeline>,
    pub(crate) active_gfx_root_sig: Option<[u8; 32]>,
    pub(crate) active_cmp_root_sig: Option<[u8; 32]>,
    pub(crate) bound_groups: [Option<BoundGroupSlot>; MAX_BIND_GROUPS],
    pub(crate) bound_vbs: [Option<BoundVertexBuf>; MAX_VERTEX_SLOTS],
    pub(crate) bound_ib: Option<BoundIndexBuf>,
    pub(crate) groups_dirty_mask: u8,
    pub(crate) vb_dirty_mask: u16,
    pub(crate) ib_dirty: bool,
    pub(crate) gfx_pipeline_dirty: bool,
    pub(crate) cmp_pipeline_dirty: bool,
    pub(crate) root_constants_shadow: [u32; 32],
    pub(crate) root_constants_dirty: bool,
    pub(crate) kept_alive_resources: Vec<ID3D12Resource>,
    pub(crate) kept_alive_pipelines: Vec<ID3D12PipelineState>,
    tracks_unsubmitted: bool,
    pub(crate) device: Dx12Device,
}

impl Drop for Dx12CommandRecorder {
    fn drop(&mut self) {
        if self.tracks_unsubmitted {
            self.tracks_unsubmitted = false;
            if let Ok(mut st) = self.device.inner.state.lock() {
                st.active_unsubmitted_recorders = st.active_unsubmitted_recorders.saturating_sub(1);
                if st.active_unsubmitted_recorders == 0 {
                    let fv = st.last_submitted_fence;
                    st.flush_deferred_retirements(fv);
                }
            }
        }
    }
}

impl Dx12CommandRecorder {
    pub(crate) fn new(device: Dx12Device) -> Self {
        let completed = device.completed_fence_value();
        let init_res = (|| -> Result<
            (
                ID3D12CommandAllocator,
                ID3D12GraphicsCommandList,
                D3D12_GPU_DESCRIPTOR_HANDLE,
                D3D12_GPU_DESCRIPTOR_HANDLE,
            ),
            GpuError,
        > {
            let mut st = device.inner.state.lock().expect("dx12 state lock");
            st.poll_retirements(completed);
            let allocator = st.acquire_command_allocator(&device.inner.device, completed)?;
            let cbv_srv_heap = st.cbv_srv_pool.raw_heap().clone();
            let sampler_heap = st.sampler_state.sampler_pool.raw_heap().clone();
            let space8_gpu = st
                .cbv_srv_pool
                .gpu_handle(0)
                .expect("cbv_srv_pool is shader visible");
            let sampler_gpu = st
                .sampler_state
                .sampler_pool
                .gpu_handle(0)
                .expect("sampler_pool is shader visible");
            drop(st);

            // SAFETY: 创建处于打开态的 DIRECT 命令列表并一次性绑定全局唯一着色器可见描述符堆。
            let cmd_list: ID3D12GraphicsCommandList = unsafe {
                let list: ID3D12GraphicsCommandList = device
                    .inner
                    .device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                    .map_err(|e| map_win32_error("CreateCommandList", e))?;
                let heaps: [Option<ID3D12DescriptorHeap>; 2] =
                    [Some(cbv_srv_heap), Some(sampler_heap)];
                list.SetDescriptorHeaps(&heaps);
                list
            };
            Ok((allocator, cmd_list, space8_gpu, sampler_gpu))
        })();

        let (allocator, cmd_list, space8_gpu_handle, sampler_heap_gpu_handle, error) =
            match init_res {
                Ok((a, l, s8, sh)) => (Some(a), Some(l), s8, sh, None),
                Err(e) => (
                    None,
                    None,
                    D3D12_GPU_DESCRIPTOR_HANDLE::default(),
                    D3D12_GPU_DESCRIPTOR_HANDLE::default(),
                    Some(e),
                ),
            };

        {
            let mut st = device.inner.state.lock().expect("dx12 state lock");
            st.active_unsubmitted_recorders = st.active_unsubmitted_recorders.saturating_add(1);
        }

        Self {
            cmd_list,
            allocator,
            space8_gpu_handle,
            sampler_heap_gpu_handle,
            error,
            tracked: HashMap::new(),
            aliasing_barriers_count: 0,
            active_pass: ActivePass::None,
            bound_gfx_pipeline: None,
            bound_cmp_pipeline: None,
            active_gfx_root_sig: None,
            active_cmp_root_sig: None,
            bound_groups: std::array::from_fn(|_| None),
            bound_vbs: std::array::from_fn(|_| None),
            bound_ib: None,
            groups_dirty_mask: 0,
            vb_dirty_mask: 0,
            ib_dirty: false,
            gfx_pipeline_dirty: false,
            cmp_pipeline_dirty: false,
            root_constants_shadow: [0u32; 32],
            root_constants_dirty: false,
            kept_alive_resources: Vec::new(),
            kept_alive_pipelines: Vec::new(),
            tracks_unsubmitted: true,
            device,
        }
    }

    pub(crate) fn finish(mut self) -> Dx12CommandBuffer {
        if !matches!(self.active_pass, ActivePass::None) {
            self.latch_invalid(
                "finish_recorder called while a render or compute pass is still active",
            );
        }
        let tracks = std::mem::replace(&mut self.tracks_unsubmitted, false);
        let device = self.device.clone();
        if let Some(err) = self.error.take() {
            return Dx12CommandBuffer {
                result: Err(err),
                tracks_unsubmitted: tracks,
                device,
            };
        }
        let (Some(allocator), Some(cmd_list)) = (self.allocator.take(), self.cmd_list.take())
        else {
            return Dx12CommandBuffer {
                result: Err(GpuError::Validation {
                    message: String::from("command recorder missing command list"),
                }),
                tracks_unsubmitted: tracks,
                device,
            };
        };
        // SAFETY: 所有渲染/计算通道已关闭，此时调用 `Close` 完成命令列表录制。
        if let Err(err) = unsafe { cmd_list.Close() } {
            return Dx12CommandBuffer {
                result: Err(map_win32_error("ID3D12GraphicsCommandList::Close", err)),
                tracks_unsubmitted: tracks,
                device,
            };
        }
        Dx12CommandBuffer {
            result: Ok(ClosedCommandPayload {
                allocator,
                cmd_list,
                tracked: std::mem::take(&mut self.tracked),
                aliasing_barriers_count: self.aliasing_barriers_count,
                kept_alive_resources: std::mem::take(&mut self.kept_alive_resources),
                kept_alive_pipelines: std::mem::take(&mut self.kept_alive_pipelines),
            }),
            tracks_unsubmitted: tracks,
            device,
        }
    }

    pub(crate) fn latch_invalid(&mut self, msg: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(GpuError::InvalidDescriptor {
                message: msg.into(),
            });
        }
    }

    pub(crate) fn require_no_active_pass(&mut self, op: &str) -> bool {
        if self.error.is_some() {
            return false;
        }
        if !matches!(self.active_pass, ActivePass::None) {
            self.latch_invalid(format!("{op} cannot be called while a pass is active"));
            return false;
        }
        true
    }

    pub(crate) fn ensure_state(
        &mut self,
        kind: TrackedResourceKind,
        resource: &ID3D12Resource,
        needed: D3D12_RESOURCE_STATES,
        is_fixed_state: bool,
    ) {
        if is_fixed_state {
            return;
        }
        if let Some(entry) = self.tracked.get_mut(&kind) {
            if entry.current_state != needed {
                if let Some(ref list) = self.cmd_list {
                    // SAFETY: 命令列表打开且 `entry.current_state` 与当前执行点严格一致。
                    unsafe { emit_transition(list, &entry.resource, entry.current_state, needed) };
                }
                entry.current_state = needed;
            } else if needed == D3D12_RESOURCE_STATE_UNORDERED_ACCESS
                && let Some(ref list) = self.cmd_list
            {
                let mut barriers = [D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                            pResource: std::mem::ManuallyDrop::new(Some(entry.resource.clone())),
                        }),
                    },
                }];
                // SAFETY: 命令列表打开且 `entry.resource` 有效；提交后显式释放 `ManuallyDrop` COM 引用杜绝泄漏。
                unsafe {
                    list.ResourceBarrier(&barriers);
                    std::mem::ManuallyDrop::drop(&mut (*barriers[0].Anonymous.UAV).pResource);
                    std::mem::ManuallyDrop::drop(&mut barriers[0].Anonymous.UAV);
                }
            }
        } else {
            self.tracked.insert(
                kind,
                TrackedState {
                    resource: resource.clone(),
                    first_state: needed,
                    current_state: needed,
                    is_fixed_state: false,
                    requires_aliasing_init: false,
                    cleared_or_discarded_aliasing: false,
                },
            );
        }
    }

    pub(crate) fn mark_aliasing_initialized(
        &mut self,
        tex_id: TextureId,
        resource: &ID3D12Resource,
        state: D3D12_RESOURCE_STATES,
    ) {
        self.ensure_state(TrackedResourceKind::Texture(tex_id), resource, state, false);
        if let Some(entry) = self.tracked.get_mut(&TrackedResourceKind::Texture(tex_id)) {
            entry.requires_aliasing_init = false;
            entry.cleared_or_discarded_aliasing = true;
        }
    }

    fn clear_pass_bindings(&mut self) {
        self.bound_gfx_pipeline = None;
        self.bound_cmp_pipeline = None;
        self.active_gfx_root_sig = None;
        self.active_cmp_root_sig = None;
        for slot in &mut self.bound_groups {
            *slot = None;
        }
        for vb in &mut self.bound_vbs {
            *vb = None;
        }
        self.bound_ib = None;
        self.groups_dirty_mask = 0;
        self.vb_dirty_mask = 0;
        self.ib_dirty = false;
        self.gfx_pipeline_dirty = false;
        self.cmp_pipeline_dirty = false;
        self.root_constants_shadow.fill(0);
        self.root_constants_dirty = false;
    }
}

impl CommandRecorder for Dx12CommandRecorder {
    fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>) {
        if !self.require_no_active_pass("begin_render_pass") {
            return;
        }
        if desc.color_attachments.len() > 8 {
            self.latch_invalid("begin_render_pass color_attachments exceeds 8");
            return;
        }
        if desc.color_attachments.is_empty() && desc.depth_stencil_attachment.is_none() {
            self.latch_invalid("begin_render_pass requires at least one color or depth attachment");
            return;
        }

        let mut pass_dim: Option<(u32, u32)> = None;
        let mut rtv_handles: Vec<D3D12_CPU_DESCRIPTOR_HANDLE> =
            Vec::with_capacity(desc.color_attachments.len());
        let mut active_colors: Vec<ActiveColorAttachment> =
            Vec::with_capacity(desc.color_attachments.len());
        let mut color_ops = Vec::with_capacity(desc.color_attachments.len());

        let resolved = (|| -> Result<_, String> {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            let mut cols = Vec::with_capacity(desc.color_attachments.len());
            for att in desc.color_attachments {
                let view = st
                    .texture_views
                    .get(&att.view.raw())
                    .ok_or_else(|| format!("unknown color attachment view {}", att.view.raw()))?;
                if view.mip_level_count != 1 {
                    return Err(String::from(
                        "color attachment view must target exactly 1 mip level",
                    ));
                }
                let rtv = view.rtv_handle.ok_or_else(|| {
                    String::from(
                        "color attachment view lacks RTV (missing RENDER_ATTACHMENT or depth format)",
                    )
                })?;
                let tex = st.textures.get(&view.texture_id.raw()).ok_or_else(|| {
                    String::from("color attachment backing texture has been destroyed")
                })?;
                if let Some((pw, ph)) = pass_dim {
                    if (pw, ph) != (view.size.width, view.size.height) {
                        return Err(String::from(
                            "render pass color attachment dimensions mismatch",
                        ));
                    }
                } else {
                    pass_dim = Some((view.size.width, view.size.height));
                }
                cols.push((
                    view.texture_id,
                    view.resource.clone(),
                    view.format,
                    rtv,
                    att.load_op,
                    att.store_op,
                    tex.needs_aliasing_first_use,
                ));
            }
            let dep = if let Some(ds) = desc.depth_stencil_attachment {
                let view = st
                    .texture_views
                    .get(&ds.view.raw())
                    .ok_or_else(|| format!("unknown depth attachment view {}", ds.view.raw()))?;
                if view.mip_level_count != 1 {
                    return Err(String::from(
                        "depth attachment view must target exactly 1 mip level",
                    ));
                }
                let dsv = view
                    .dsv_handle
                    .ok_or_else(|| String::from("depth attachment view lacks DSV"))?;
                let tex = st.textures.get(&view.texture_id.raw()).ok_or_else(|| {
                    String::from("depth attachment backing texture has been destroyed")
                })?;
                if let Some((pw, ph)) = pass_dim {
                    if (pw, ph) != (view.size.width, view.size.height) {
                        return Err(String::from(
                            "render pass depth attachment dimensions mismatch",
                        ));
                    }
                } else {
                    pass_dim = Some((view.size.width, view.size.height));
                }
                Some((
                    view.texture_id,
                    view.resource.clone(),
                    view.format,
                    dsv,
                    ds.depth_load_op,
                    ds.depth_store_op,
                    tex.needs_aliasing_first_use,
                ))
            } else {
                None
            };
            Ok((cols, dep))
        })();
        let (resolved_colors, resolved_depth) = match resolved {
            Ok(v) => v,
            Err(msg) => {
                self.latch_invalid(msg);
                return;
            }
        };

        let (pass_w, pass_h) = pass_dim.expect("at least one attachment");

        // 检查重复颜色附件并执行状态转换 + 别名首次使用校验。
        for (tex_id, res, fmt, rtv, load_op, store_op, needs_aliasing_init) in resolved_colors {
            if active_colors.iter().any(|c| c.texture_id == tex_id) {
                self.latch_invalid("duplicate texture bound to multiple color attachments");
                return;
            }
            let (tracked_requires_init, already_init) = self
                .tracked
                .get(&TrackedResourceKind::Texture(tex_id))
                .map_or((false, false), |t| {
                    (t.requires_aliasing_init, t.cleared_or_discarded_aliasing)
                });
            if (needs_aliasing_init || tracked_requires_init)
                && !already_init
                && matches!(load_op, LoadOp::Load)
            {
                self.latch_invalid(
                    "aliased transient texture forbids LoadOp::Load before Clear or Discard",
                );
                return;
            }
            self.ensure_state(
                TrackedResourceKind::Texture(tex_id),
                &res,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                false,
            );
            if matches!(load_op, LoadOp::Clear(_) | LoadOp::DontCare) {
                self.mark_aliasing_initialized(tex_id, &res, D3D12_RESOURCE_STATE_RENDER_TARGET);
            }
            self.kept_alive_resources.push(res.clone());
            rtv_handles.push(rtv);
            color_ops.push((res.clone(), rtv, load_op));
            active_colors.push(ActiveColorAttachment {
                texture_id: tex_id,
                resource: res,
                format: fmt,
                store_op,
            });
        }

        let mut dsv_handle: Option<D3D12_CPU_DESCRIPTOR_HANDLE> = None;
        let mut active_depth = None;
        let mut depth_op = None;
        if let Some((tex_id, res, fmt, dsv, load_op, store_op, needs_aliasing_init)) =
            resolved_depth
        {
            let (tracked_requires_init, already_init) = self
                .tracked
                .get(&TrackedResourceKind::Texture(tex_id))
                .map_or((false, false), |t| {
                    (t.requires_aliasing_init, t.cleared_or_discarded_aliasing)
                });
            if (needs_aliasing_init || tracked_requires_init)
                && !already_init
                && matches!(load_op, LoadOp::Load)
            {
                self.latch_invalid(
                    "aliased transient depth texture forbids LoadOp::Load before Clear or Discard",
                );
                return;
            }
            self.ensure_state(
                TrackedResourceKind::Texture(tex_id),
                &res,
                D3D12_RESOURCE_STATE_DEPTH_WRITE,
                false,
            );
            if matches!(load_op, LoadOp::Clear(_) | LoadOp::DontCare) {
                self.mark_aliasing_initialized(tex_id, &res, D3D12_RESOURCE_STATE_DEPTH_WRITE);
            }
            self.kept_alive_resources.push(res.clone());
            dsv_handle = Some(dsv);
            depth_op = Some((res.clone(), dsv, load_op));
            active_depth = Some(ActiveDepthAttachment {
                texture_id: tex_id,
                resource: res,
                format: fmt,
                store_op,
            });
        }

        if let Some(ref list) = self.cmd_list {
            // SAFETY: 所有附件均已转换至 `RENDER_TARGET` / `DEPTH_WRITE` 且 RTV/DSV 句柄有效。
            unsafe {
                for (res, _, load_op) in &color_ops {
                    if matches!(load_op, LoadOp::DontCare) {
                        list.DiscardResource(res, None);
                    }
                }
                if let Some((ref res, _, load_op)) = depth_op
                    && matches!(load_op, LoadOp::DontCare)
                {
                    list.DiscardResource(res, None);
                }
                list.OMSetRenderTargets(
                    rtv_handles.len() as u32,
                    if rtv_handles.is_empty() {
                        None
                    } else {
                        Some(rtv_handles.as_ptr())
                    },
                    false,
                    dsv_handle.as_ref().map(|h| h as *const _),
                );
                for (_, rtv, load_op) in &color_ops {
                    if let LoadOp::Clear(c) = load_op {
                        let rgba = [c.r as f32, c.g as f32, c.b as f32, c.a as f32];
                        list.ClearRenderTargetView(*rtv, &rgba, None);
                    }
                }
                if let Some((_, dsv, LoadOp::Clear(d))) = depth_op {
                    list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, d, 0, None);
                }
                // 默认初始化视口与裁剪矩形覆盖全附件（与 WebGPU/Metal/Vulkan 语义严格一致）。
                let vp = D3D12_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: pass_w as f32,
                    Height: pass_h as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                let sc = RECT {
                    left: 0,
                    top: 0,
                    right: pass_w as i32,
                    bottom: pass_h as i32,
                };
                list.RSSetViewports(&[vp]);
                list.RSSetScissorRects(&[sc]);
            }
        }

        self.clear_pass_bindings();
        self.active_pass = ActivePass::Render {
            width: pass_w,
            height: pass_h,
            opacity_class: desc.opacity_class,
            colors: active_colors,
            depth: active_depth,
        };
    }

    fn end_render_pass(&mut self) {
        if self.error.is_some() {
            return;
        }
        let pass = std::mem::replace(&mut self.active_pass, ActivePass::None);
        let ActivePass::Render { colors, depth, .. } = pass else {
            self.active_pass = pass;
            self.latch_invalid("end_render_pass called without an active render pass");
            return;
        };
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 解除渲染目标绑定，并对 `StoreOp::Discard` 附件执行硬件丢弃提示。
            unsafe {
                list.OMSetRenderTargets(0, None, false, None);
                for c in &colors {
                    if c.store_op == StoreOp::Discard {
                        list.DiscardResource(&c.resource, None);
                    }
                }
                if let Some(ref d) = depth
                    && d.store_op == StoreOp::Discard
                {
                    list.DiscardResource(&d.resource, None);
                }
            }
        }
        self.clear_pass_bindings();
    }

    fn begin_compute_pass(&mut self, _desc: &ComputePassDescriptor<'_>) {
        if !self.require_no_active_pass("begin_compute_pass") {
            return;
        }
        self.clear_pass_bindings();
        self.active_pass = ActivePass::Compute;
    }

    fn end_compute_pass(&mut self) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActivePass::Compute) {
            self.latch_invalid("end_compute_pass called without an active compute pass");
            return;
        }
        self.active_pass = ActivePass::None;
        self.clear_pass_bindings();
    }

    fn set_pipeline(&mut self, pipeline: RenderPipelineId) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActivePass::Render { .. }) {
            self.latch_invalid("set_pipeline requires an active render pass");
            return;
        }
        let resolved = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            st.render_pipelines
                .get(&pipeline.raw())
                .map(|p| BoundGfxPipeline {
                    pso: p.pso.clone(),
                    root_sig: Arc::clone(&p.root_sig),
                    topology: p.topology,
                    vertex_strides: p.vertex_strides.clone(),
                    color_formats: p.color_formats.clone(),
                    depth_format: p.depth_format,
                    uses_dual_source_lcd: p.uses_dual_source_lcd,
                })
        };
        let Some(p) = resolved else {
            self.latch_invalid(format!("unknown render pipeline id {}", pipeline.raw()));
            return;
        };
        self.kept_alive_pipelines.push(p.pso.clone());
        self.bound_gfx_pipeline = Some(p);
        self.gfx_pipeline_dirty = true;
    }

    fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActivePass::Compute) {
            self.latch_invalid("set_compute_pipeline requires an active compute pass");
            return;
        }
        let resolved = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            st.compute_pipelines
                .get(&pipeline.raw())
                .map(|p| BoundCmpPipeline {
                    pso: p.pso.clone(),
                    root_sig: Arc::clone(&p.root_sig),
                })
        };
        let Some(p) = resolved else {
            self.latch_invalid(format!("unknown compute pipeline id {}", pipeline.raw()));
            return;
        };
        self.kept_alive_pipelines.push(p.pso.clone());
        self.bound_cmp_pipeline = Some(p);
        self.cmp_pipeline_dirty = true;
    }

    fn set_bind_slots(&mut self, group: u32, bind_group: BindGroupId, dynamic_offsets: &[u32]) {
        if self.error.is_some() {
            return;
        }
        if matches!(self.active_pass, ActivePass::None) {
            self.latch_invalid("set_bind_slots requires an active render or compute pass");
            return;
        }
        let g = group as usize;
        if g >= MAX_BIND_GROUPS {
            self.latch_invalid(format!(
                "set_bind_slots group {group} >= max {MAX_BIND_GROUPS}"
            ));
            return;
        }
        let resolved = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            st.bind_groups
                .get(&bind_group.raw())
                .map(|bg| BoundGroupSlot {
                    layout_fingerprint: bg.layout_fingerprint,
                    table_gpu_handle: bg.table_gpu_handle,
                    dynamic_ubos: bg.dynamic_ubos.clone(),
                    dynamic_offsets: dynamic_offsets.to_vec(),
                    referenced_resources: bg.referenced_resources.clone(),
                    sampled_textures: bg.sampled_textures.clone(),
                })
        };
        let Some(slot) = resolved else {
            self.latch_invalid(format!("unknown bind group id {}", bind_group.raw()));
            return;
        };
        for r in &slot.referenced_resources {
            self.kept_alive_resources.push(r.resource.clone());
        }
        for u in &slot.dynamic_ubos {
            self.kept_alive_resources.push(u.resource.clone());
        }
        self.bound_groups[g] = Some(slot);
        self.groups_dirty_mask |= 1u8 << g;
    }

    fn set_vertex_buffer(&mut self, slot: u32, buffer: BufferId, offset: u64, size: Option<u64>) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActivePass::Render { .. }) {
            self.latch_invalid("set_vertex_buffer requires an active render pass");
            return;
        }
        let slot_idx = slot as usize;
        if slot_idx >= MAX_VERTEX_SLOTS {
            self.latch_invalid(format!(
                "set_vertex_buffer slot {slot} >= max {MAX_VERTEX_SLOTS}"
            ));
            return;
        }
        let info = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            st.buffers.get(&buffer.raw()).map(|b| {
                (
                    b.resource.clone(),
                    b.gpu_va,
                    b.logical_size,
                    b.usage,
                    b.is_fixed_state,
                )
            })
        };
        let Some((res, gpu_va, logical_size, usage, is_fixed_state)) = info else {
            self.latch_invalid(format!("unknown vertex buffer id {}", buffer.raw()));
            return;
        };
        if !usage.contains(BufferUsages::VERTEX) {
            self.latch_invalid("set_vertex_buffer buffer lacks VERTEX usage");
            return;
        }
        if !offset.is_multiple_of(4) || offset > logical_size {
            self.latch_invalid(format!("set_vertex_buffer offset {offset} invalid"));
            return;
        }
        let slice_len = size.unwrap_or(logical_size - offset);
        if slice_len == 0
            || offset
                .checked_add(slice_len)
                .is_none_or(|e| e > logical_size)
        {
            self.latch_invalid(format!(
                "set_vertex_buffer slice {offset}..+{slice_len} invalid for size {logical_size}"
            ));
            return;
        }
        let Ok(size_u32) = u32::try_from(slice_len) else {
            self.latch_invalid("set_vertex_buffer size exceeds u32");
            return;
        };
        self.kept_alive_resources.push(res.clone());
        self.bound_vbs[slot_idx] = Some(BoundVertexBuf {
            buffer_id: buffer,
            resource: res,
            gpu_va: gpu_va + offset,
            size_bytes: size_u32,
            is_fixed_state,
        });
        self.vb_dirty_mask |= 1u16 << slot_idx;
    }

    fn set_index_buffer(
        &mut self,
        buffer: BufferId,
        format: IndexFormat,
        offset: u64,
        size: Option<u64>,
    ) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActivePass::Render { .. }) {
            self.latch_invalid("set_index_buffer requires an active render pass");
            return;
        }
        let info = {
            let st = self.device.inner.state.lock().expect("dx12 state lock");
            st.buffers.get(&buffer.raw()).map(|b| {
                (
                    b.resource.clone(),
                    b.gpu_va,
                    b.logical_size,
                    b.usage,
                    b.is_fixed_state,
                )
            })
        };
        let Some((res, gpu_va, logical_size, usage, is_fixed_state)) = info else {
            self.latch_invalid(format!("unknown index buffer id {}", buffer.raw()));
            return;
        };
        if !usage.contains(BufferUsages::INDEX) {
            self.latch_invalid("set_index_buffer buffer lacks INDEX usage");
            return;
        }
        let (_, elem_align) = to_dxgi_index_format(format);
        if !offset.is_multiple_of(elem_align) || offset > logical_size {
            self.latch_invalid(format!("set_index_buffer offset {offset} invalid"));
            return;
        }
        let slice_len = size.unwrap_or(logical_size - offset);
        if slice_len == 0
            || offset
                .checked_add(slice_len)
                .is_none_or(|e| e > logical_size)
        {
            self.latch_invalid(format!(
                "set_index_buffer slice {offset}..+{slice_len} invalid for size {logical_size}"
            ));
            return;
        }
        let Ok(size_u32) = u32::try_from(slice_len) else {
            self.latch_invalid("set_index_buffer size exceeds u32");
            return;
        };
        self.kept_alive_resources.push(res.clone());
        self.bound_ib = Some(BoundIndexBuf {
            buffer_id: buffer,
            resource: res,
            gpu_va: gpu_va + offset,
            size_bytes: size_u32,
            format,
            is_fixed_state,
        });
        self.ib_dirty = true;
    }

    fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
        if self.error.is_some() {
            return;
        }
        let limit = match self.active_pass {
            ActivePass::Render { .. } => self
                .bound_gfx_pipeline
                .as_ref()
                .map(|p| p.root_sig.root_constants_bytes),
            ActivePass::Compute => self
                .bound_cmp_pipeline
                .as_ref()
                .map(|p| p.root_sig.root_constants_bytes),
            ActivePass::None => {
                self.latch_invalid("set_root_constants requires an active render or compute pass");
                return;
            }
        };
        let Some(limit) = limit else {
            self.latch_invalid("set_root_constants requires a bound pipeline");
            return;
        };
        let data_len_u32 = u32::try_from(data.len()).ok();
        if !offset_bytes.is_multiple_of(4)
            || !data.len().is_multiple_of(4)
            || data_len_u32
                .and_then(|len| offset_bytes.checked_add(len))
                .is_none_or(|end| end > limit)
        {
            self.latch_invalid(format!(
                "set_root_constants offset={offset_bytes} len={} exceeds pipeline root_constants_bytes={limit}",
                data.len()
            ));
            return;
        }
        if data.is_empty() {
            return;
        }
        let base_word = (offset_bytes / 4) as usize;
        for (i, chunk) in data.as_chunks::<4>().0.iter().enumerate() {
            self.root_constants_shadow[base_word + i] = u32::from_le_bytes(*chunk);
        }
        self.root_constants_dirty = true;
    }

    fn set_scissor_rect(&mut self, rect: RectU32) {
        if self.error.is_some() {
            return;
        }
        let ActivePass::Render { width, height, .. } = self.active_pass else {
            self.latch_invalid("set_scissor_rect requires an active render pass");
            return;
        };
        let Some(x1) = rect.x.checked_add(rect.width) else {
            self.latch_invalid("set_scissor_rect x + width overflow");
            return;
        };
        let Some(y1) = rect.y.checked_add(rect.height) else {
            self.latch_invalid("set_scissor_rect y + height overflow");
            return;
        };
        if x1 > width || y1 > height {
            self.latch_invalid(format!(
                "set_scissor_rect {rect:?} exceeds render pass bounds {width}x{height}"
            ));
            return;
        }
        let sc = RECT {
            left: rect.x as i32,
            top: rect.y as i32,
            right: x1 as i32,
            bottom: y1 as i32,
        };
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 裁剪矩形在渲染通道边界内且命令列表打开。
            unsafe {
                list.RSSetScissorRects(&[sc]);
            }
        }
    }

    fn set_viewport(&mut self, viewport: ViewportRect) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActivePass::Render { .. }) {
            self.latch_invalid("set_viewport requires an active render pass");
            return;
        }
        if !viewport.x.is_finite()
            || !viewport.y.is_finite()
            || !viewport.width.is_finite()
            || !viewport.height.is_finite()
            || !viewport.min_depth.is_finite()
            || !viewport.max_depth.is_finite()
            || viewport.width <= 0.0
            || viewport.height <= 0.0
            || viewport.min_depth < 0.0
            || viewport.max_depth > 1.0
            || viewport.min_depth > viewport.max_depth
        {
            self.latch_invalid(format!("invalid viewport {viewport:?}"));
            return;
        }
        let vp = D3D12_VIEWPORT {
            TopLeftX: viewport.x,
            TopLeftY: viewport.y,
            Width: viewport.width,
            Height: viewport.height,
            MinDepth: viewport.min_depth,
            MaxDepth: viewport.max_depth,
        };
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 视口参数均有限且范围合法。
            unsafe {
                list.RSSetViewports(&[vp]);
            }
        }
    }

    fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        if self.error.is_some() {
            return;
        }
        if vertices.start > vertices.end || instances.start > instances.end {
            self.latch_invalid(format!(
                "inverted draw range vertices={vertices:?} instances={instances:?}"
            ));
            return;
        }
        if !self.flush_graphics_state(false) {
            return;
        }
        let v_count = vertices.end - vertices.start;
        let i_count = instances.end - instances.start;
        if v_count == 0 || i_count == 0 {
            return;
        }
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 图形根签名、PSO、描述符表、顶点缓冲与附件均已校验并刷新。
            unsafe {
                list.DrawInstanced(v_count, i_count, vertices.start, instances.start);
            }
        }
    }

    fn draw_indexed(&mut self, indices: Range<u32>, base_vertex: i32, instances: Range<u32>) {
        if self.error.is_some() {
            return;
        }
        if indices.start > indices.end || instances.start > instances.end {
            self.latch_invalid(format!(
                "inverted draw_indexed range indices={indices:?} instances={instances:?}"
            ));
            return;
        }
        if !self.flush_graphics_state(true) {
            return;
        }
        let idx_count = indices.end - indices.start;
        let inst_count = instances.end - instances.start;
        if idx_count == 0 || inst_count == 0 {
            return;
        }
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 索引缓冲与全部图形状态均已校验并刷新。
            unsafe {
                list.DrawIndexedInstanced(
                    idx_count,
                    inst_count,
                    indices.start,
                    base_vertex,
                    instances.start,
                );
            }
        }
    }

    fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32) {
        if !self.flush_compute_state() {
            return;
        }
        if workgroups_x == 0 || workgroups_y == 0 || workgroups_z == 0 {
            return;
        }
        if let Some(ref list) = self.cmd_list {
            // SAFETY: 计算根签名、PSO 与资源状态均已校验并刷新。
            unsafe {
                list.Dispatch(workgroups_x, workgroups_y, workgroups_z);
            }
        }
    }

    fn copy_buffer_to_buffer(
        &mut self,
        src: BufferId,
        src_offset: u64,
        dst: BufferId,
        dst_offset: u64,
        size: u64,
    ) {
        self.copy_buffer_to_buffer_impl(src, src_offset, dst, dst_offset, size);
    }

    fn copy_texture_region(
        &mut self,
        src: TextureCopyOrigin,
        dst: TextureCopyOrigin,
        extent: Extent3d,
    ) {
        self.copy_texture_region_impl(src, dst, extent);
    }

    fn copy_texture_to_buffer(
        &mut self,
        src: TextureCopyOrigin,
        dst_buffer: BufferId,
        layout: TextureDataLayout,
        extent: Extent3d,
    ) {
        self.copy_texture_to_buffer_impl(src, dst_buffer, layout, extent);
    }

    fn clear_resource(&mut self, view: TextureViewId, color: ClearColor) {
        self.clear_resource_impl(view, color);
    }

    fn resource_barrier(&mut self, barriers: &[ResourceBarrier]) {
        self.resource_barrier_impl(barriers);
    }

    fn aliasing_barrier(&mut self, barriers: &[AliasingBarrier]) {
        self.aliasing_barrier_impl(barriers);
    }
}

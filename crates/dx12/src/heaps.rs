//! D3D12 描述符堆管理（CBV/SRV/UAV、RTV、DSV、2048 槽 `nagaSamplerHeap`）、持久映射上传环与
//! 严格三类互斥 `D3D12_RESOURCE_HEAP_TIER_1` Placed-Heap 瞬态资源池。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_NONE, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE,
    D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_RANGE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12DescriptorHeap,
    ID3D12Device, ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use zenui_gpu::{
    AddressMode, Extent3d, FilterMode, GpuError, NAGA_SAMPLER_HEAP_CAPACITY,
    SAMPLER_HEAP_SLOT_LINEAR_CLAMP, SAMPLER_HEAP_SLOT_NEAREST_CLAMP,
    SAMPLER_HEAP_SLOT_TRILINEAR_CLAMP, SamplerDescriptor, TextureDimension, TextureFormat,
    TextureUsages, TransientHeapClass, TransientPoolStats, TransientResourceRole,
};

use crate::conv::{
    map_win32_error, to_d3d12_dimension, to_d3d12_heap_class_flags, to_d3d12_sampler_desc,
    to_dxgi_resource_format,
};

/// `space8` 恒等采样器索引表保留槽数（覆盖 `@group(0..=7)` 的 `t0..=t7, space8`）。
pub(crate) const SPACE8_INDEX_SRV_SLOTS: u32 = 8;

/// 简单合并式空闲区间分配器（用于描述符槽位与 Placed-Heap 字节偏移管理）。
#[derive(Debug)]
pub(crate) struct RangeAllocator {
    free: Vec<(u64, u64)>,
}

impl RangeAllocator {
    pub(crate) fn new(start: u64, len: u64) -> Self {
        let mut free = Vec::new();
        if len > 0 {
            free.push((start, len));
        }
        Self { free }
    }

    pub(crate) fn alloc(&mut self, size: u64, alignment: u64) -> Option<u64> {
        if size == 0 || alignment == 0 {
            return None;
        }
        for idx in 0..self.free.len() {
            let (base, avail) = self.free[idx];
            let aligned = base.checked_next_multiple_of(alignment)?;
            let pad = aligned.checked_sub(base)?;
            let needed = pad.checked_add(size)?;
            if needed <= avail {
                let tail_start = aligned + size;
                let tail_len = avail - needed;
                self.free.remove(idx);
                if pad > 0 {
                    self.free.insert(idx, (base, pad));
                    if tail_len > 0 {
                        self.free.insert(idx + 1, (tail_start, tail_len));
                    }
                } else if tail_len > 0 {
                    self.free.insert(idx, (tail_start, tail_len));
                }
                return Some(aligned);
            }
        }
        None
    }

    pub(crate) fn free(&mut self, offset: u64, size: u64) {
        if size == 0 {
            return;
        }
        let pos = self
            .free
            .binary_search_by_key(&offset, |&(start, _)| start)
            .unwrap_or_else(|p| p);
        self.free.insert(pos, (offset, size));
        // 向后合并相邻空闲段。
        if pos + 1 < self.free.len() {
            let (cur_s, cur_l) = self.free[pos];
            let (next_s, next_l) = self.free[pos + 1];
            if cur_s.saturating_add(cur_l) == next_s {
                self.free[pos].1 = cur_l.saturating_add(next_l);
                self.free.remove(pos + 1);
            }
        }
        // 向前合并相邻空闲段。
        if pos > 0 {
            let (prev_s, prev_l) = self.free[pos - 1];
            let (cur_s, cur_l) = self.free[pos];
            if prev_s.saturating_add(prev_l) == cur_s {
                self.free[pos - 1].1 = prev_l.saturating_add(cur_l);
                self.free.remove(pos);
            }
        }
    }
}

/// 单个 D3D12 描述符堆及其合并式槽位分配器。
pub(crate) struct DescriptorPool {
    heap: ID3D12DescriptorHeap,
    cpu_start: D3D12_CPU_DESCRIPTOR_HANDLE,
    gpu_start: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
    increment: u32,
    capacity: u32,
    allocator: RangeAllocator,
}

impl DescriptorPool {
    pub(crate) fn new(
        device: &ID3D12Device,
        heap_type: D3D12_DESCRIPTOR_HEAP_TYPE,
        capacity: u32,
        shader_visible: bool,
        reserved_prefix: u32,
    ) -> Result<Self, GpuError> {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: heap_type,
            NumDescriptors: capacity,
            Flags: if shader_visible {
                D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE
            } else {
                D3D12_DESCRIPTOR_HEAP_FLAG_NONE
            },
            NodeMask: 0,
        };
        // SAFETY: `device` 为有效 D3D12 设备，`desc` 参数合法。
        let heap: ID3D12DescriptorHeap = unsafe {
            device
                .CreateDescriptorHeap(&desc)
                .map_err(|e| map_win32_error("CreateDescriptorHeap", e))?
        };
        // SAFETY: `heap` 刚创建成功，查询起止描述符句柄与步长安全。
        let (cpu_start, gpu_start, increment) = unsafe {
            let cpu = heap.GetCPUDescriptorHandleForHeapStart();
            let gpu = if shader_visible {
                Some(heap.GetGPUDescriptorHandleForHeapStart())
            } else {
                None
            };
            let inc = device.GetDescriptorHandleIncrementSize(heap_type);
            (cpu, gpu, inc)
        };
        let alloc_start = u64::from(reserved_prefix.min(capacity));
        let alloc_len = u64::from(capacity).saturating_sub(alloc_start);
        Ok(Self {
            heap,
            cpu_start,
            gpu_start,
            increment,
            capacity,
            allocator: RangeAllocator::new(alloc_start, alloc_len),
        })
    }

    pub(crate) fn raw_heap(&self) -> &ID3D12DescriptorHeap {
        &self.heap
    }

    pub(crate) fn cpu_handle(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        debug_assert!(index < self.capacity);
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self
                .cpu_start
                .ptr
                .wrapping_add((index as usize) * (self.increment as usize)),
        }
    }

    pub(crate) fn gpu_handle(&self, index: u32) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        debug_assert!(index < self.capacity);
        self.gpu_start.map(|base| D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: base
                .ptr
                .wrapping_add(u64::from(index) * u64::from(self.increment)),
        })
    }

    pub(crate) fn alloc(&mut self, count: u32) -> Option<u32> {
        self.allocator
            .alloc(u64::from(count), 1)
            .and_then(|v| u32::try_from(v).ok())
    }

    pub(crate) fn free(&mut self, start: u32, count: u32) {
        self.allocator.free(u64::from(start), u64::from(count));
    }
}

/// 规范槽 `0..3` 预初始化、动态槽 `3..2048` 按需懒初始化的全局非比较采样器堆（`nagaSamplerHeap[2048]`）与 `space8` 恒等索引结构化缓冲。
pub(crate) struct GlobalSamplerState {
    pub(crate) sampler_pool: DescriptorPool,
    /// 常驻 GPU 的 2048×`u32` 恒等索引表（`[0, 1, ..., 2047]`），供 `nagaGroup{G}SamplerIndexArray` 使用。
    _identity_index_buffer: ID3D12Resource,
}

impl GlobalSamplerState {
    pub(crate) fn new(
        device: &ID3D12Device,
        cbv_srv_pool: &DescriptorPool,
    ) -> Result<Self, GpuError> {
        // 槽 0 = NearestClamp，槽 1 = LinearClamp，槽 2 = TrilinearClamp 预初始化；
        // 槽 3..2048 留作 `create_sampler` 按需懒初始化（离线 AOT 清单仅静态引用槽 `{0, 1, 2}`）。
        let sampler_pool = DescriptorPool::new(
            device,
            D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
            NAGA_SAMPLER_HEAP_CAPACITY,
            true,
            3,
        )?;

        let nearest_desc = to_d3d12_sampler_desc(&SamplerDescriptor {
            label: None,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Nearest,
            min_filter: FilterMode::Nearest,
            mipmap_filter: FilterMode::Nearest,
        });
        let linear_desc = to_d3d12_sampler_desc(&SamplerDescriptor {
            label: None,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Nearest,
        });
        let trilinear_desc = to_d3d12_sampler_desc(&SamplerDescriptor {
            label: None,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Linear,
        });

        // SAFETY: 槽 0/1/2 位于 `sampler_pool` 合法范围内，启动期仅初始化这三个规范静态采样器槽，
        // 其余动态槽由 `Dx12Device::create_sampler` 在任何着色器引用之前写入。
        unsafe {
            device.CreateSampler(
                &nearest_desc,
                sampler_pool.cpu_handle(SAMPLER_HEAP_SLOT_NEAREST_CLAMP),
            );
            device.CreateSampler(
                &linear_desc,
                sampler_pool.cpu_handle(SAMPLER_HEAP_SLOT_LINEAR_CLAMP),
            );
            device.CreateSampler(
                &trilinear_desc,
                sampler_pool.cpu_handle(SAMPLER_HEAP_SLOT_TRILINEAR_CLAMP),
            );
        }

        // 在 UPLOAD 堆创建一次性写入、只读常驻的 2048×u32 恒等索引结构化缓冲（8 KiB，天然处于 GENERIC_READ，零上传同步开销）。
        let byte_len = u64::from(NAGA_SAMPLER_HEAP_CAPACITY) * 4;
        let identity_index_buffer = create_upload_buffer_raw(device, byte_len)?;
        // SAFETY: `identity_index_buffer` 位于 UPLOAD 堆，映射后写入 `2048 * 4` 字节立即解除映射。
        unsafe {
            let mut ptr = std::ptr::null_mut();
            let empty_read = D3D12_RANGE { Begin: 0, End: 0 };
            identity_index_buffer
                .Map(0, Some(&empty_read), Some(&mut ptr))
                .map_err(|e| map_win32_error("Map(sampler identity index buffer)", e))?;
            let slice = std::slice::from_raw_parts_mut(
                ptr.cast::<u32>(),
                NAGA_SAMPLER_HEAP_CAPACITY as usize,
            );
            for (i, slot) in slice.iter_mut().enumerate() {
                *slot = i as u32;
            }
            let written = D3D12_RANGE {
                Begin: 0,
                End: byte_len as usize,
            };
            identity_index_buffer.Unmap(0, Some(&written));
        }

        // 在着色器可见 CBV/SRV/UAV 堆前 8 槽写入相同的 `StructuredBuffer<uint>` SRV（对应 `t0..=t7, space8`）。
        let srv_desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_UNKNOWN,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    FirstElement: 0,
                    NumElements: NAGA_SAMPLER_HEAP_CAPACITY,
                    StructureByteStride: 4,
                    Flags: D3D12_BUFFER_SRV_FLAG_NONE,
                },
            },
        };
        // SAFETY: 槽 `0..8` 属于 `cbv_srv_pool` 预留前缀区间，`identity_index_buffer` 存活至设备释放。
        unsafe {
            for slot in 0..SPACE8_INDEX_SRV_SLOTS {
                device.CreateShaderResourceView(
                    &identity_index_buffer,
                    Some(&srv_desc),
                    cbv_srv_pool.cpu_handle(slot),
                );
            }
        }

        Ok(Self {
            sampler_pool,
            _identity_index_buffer: identity_index_buffer,
        })
    }
}

/// 判定采样器描述是否命中全局采样器堆保留槽（`0 = NearestClamp`、`1 = LinearClamp`、`2 = TrilinearClamp`）。
pub(crate) const fn canonical_sampler_slot(desc: &SamplerDescriptor<'_>) -> Option<u32> {
    if !matches!(
        (
            desc.address_mode_u,
            desc.address_mode_v,
            desc.address_mode_w
        ),
        (
            AddressMode::ClampToEdge,
            AddressMode::ClampToEdge,
            AddressMode::ClampToEdge
        )
    ) {
        return None;
    }
    match (desc.min_filter, desc.mag_filter, desc.mipmap_filter) {
        (FilterMode::Nearest, FilterMode::Nearest, FilterMode::Nearest) => {
            Some(SAMPLER_HEAP_SLOT_NEAREST_CLAMP)
        }
        (FilterMode::Linear, FilterMode::Linear, FilterMode::Nearest) => {
            Some(SAMPLER_HEAP_SLOT_LINEAR_CLAMP)
        }
        (FilterMode::Linear, FilterMode::Linear, FilterMode::Linear) => {
            Some(SAMPLER_HEAP_SLOT_TRILINEAR_CLAMP)
        }
        _ => None,
    }
}

/// 创建 `D3D12_HEAP_TYPE_UPLOAD` 缓冲区（恒处 `D3D12_RESOURCE_STATE_GENERIC_READ`）。
pub(crate) fn create_upload_buffer_raw(
    device: &ID3D12Device,
    size_bytes: u64,
) -> Result<ID3D12Resource, GpuError> {
    let heap_props = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size_bytes.max(4),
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
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: `device` 有效，传入的 UPLOAD 堆属性与缓冲描述完全符合 D3D12 约束。
    unsafe {
        device
            .CreateCommittedResource(
                &heap_props,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut resource,
            )
            .map_err(|e| map_win32_error("CreateCommittedResource(upload)", e))?;
    }
    resource.ok_or_else(|| GpuError::OutOfMemory {
        message: String::from("CreateCommittedResource returned null upload buffer"),
    })
}

/// 持久映射的 CPU 写入缓冲块（供 `stage_upload_slice` 与 `PendingUploads` 暂存使用）。
pub(crate) struct MappedUploadChunk {
    pub(crate) resource: ID3D12Resource,
    mapped_ptr: *mut u8,
    pub(crate) capacity: u64,
    pub(crate) cursor: u64,
    pub(crate) gpu_va: u64,
}

// SAFETY: `MappedUploadChunk` 仅在设备互斥锁保护下被访问与写入，`mapped_ptr` 在 `resource` 释放前始终有效。
unsafe impl Send for MappedUploadChunk {}

impl MappedUploadChunk {
    pub(crate) fn new(device: &ID3D12Device, capacity: u64) -> Result<Self, GpuError> {
        let aligned_cap = capacity
            .max(64 * 1024)
            .checked_next_multiple_of(256)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("upload chunk capacity overflow"),
            })?;
        let resource = create_upload_buffer_raw(device, aligned_cap)?;
        let mut ptr = std::ptr::null_mut();
        let empty_read = D3D12_RANGE { Begin: 0, End: 0 };
        // SAFETY: `resource` 为 UPLOAD 堆缓冲，支持持久映射至 `Drop` 时解除映射。
        let gpu_va = unsafe {
            resource
                .Map(0, Some(&empty_read), Some(&mut ptr))
                .map_err(|e| map_win32_error("Map(upload chunk)", e))?;
            resource.GetGPUVirtualAddress()
        };
        if ptr.is_null() {
            return Err(GpuError::OutOfMemory {
                message: String::from("D3D12 upload buffer Map returned null"),
            });
        }
        Ok(Self {
            resource,
            mapped_ptr: ptr.cast::<u8>(),
            capacity: aligned_cap,
            cursor: 0,
            gpu_va,
        })
    }

    pub(crate) fn write_aligned(&mut self, offset: u64, data: &[u8], advance: u64) {
        let raw_len = data.len() as u64;
        debug_assert!(offset.saturating_add(advance) <= self.capacity);
        // SAFETY: 调用方持有独占 `&mut self` 且 `[offset, offset + advance)` 位于已持久映射区间内。
        unsafe {
            if !data.is_empty() {
                std::ptr::copy_nonoverlapping(
                    data.as_ptr(),
                    self.mapped_ptr.add(offset as usize),
                    data.len(),
                );
            }
            let tail = (advance - raw_len) as usize;
            if tail > 0 {
                std::ptr::write_bytes(self.mapped_ptr.add((offset + raw_len) as usize), 0, tail);
            }
        }
    }

    pub(crate) fn try_alloc_raw(&mut self, alignment: u64, size: u64) -> Option<(u64, &mut [u8])> {
        let offset = self.cursor.checked_next_multiple_of(alignment)?;
        let end = offset.checked_add(size)?;
        if end > self.capacity {
            return None;
        }
        self.cursor = end;
        // SAFETY: 返回的可变切片独占 `[offset, offset + size)` 区间，生命周期绑定至 `&mut self`。
        let slice = unsafe {
            std::slice::from_raw_parts_mut(self.mapped_ptr.add(offset as usize), size as usize)
        };
        Some((offset, slice))
    }
}

impl Drop for MappedUploadChunk {
    fn drop(&mut self) {
        // SAFETY: 与构造期 `Map(0, ...)` 成对解除映射，随后释放 `resource` COM 对象。
        unsafe {
            self.resource.Unmap(0, None);
        }
    }
}

/// 单个遵循 `D3D12_RESOURCE_HEAP_TIER_1` 互斥标志的底层 `ID3D12Heap` 物理显存块。
pub(crate) struct PlacedHeapSlab {
    pub(crate) heap: ID3D12Heap,
    free_ranges: Mutex<RangeAllocator>,
}

impl PlacedHeapSlab {
    fn new(
        device: &ID3D12Device,
        class: TransientHeapClass,
        size_bytes: u64,
    ) -> Result<Arc<Self>, GpuError> {
        let aligned_size = size_bytes
            .max(D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64)
            .checked_next_multiple_of(D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("placed heap slab size overflow"),
            })?;
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: aligned_size,
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            Alignment: D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64,
            Flags: to_d3d12_heap_class_flags(class),
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: 按 `TransientHeapClass` 精确设置 Tier-1 互斥堆标志创建 `DEFAULT` 堆。
        unsafe {
            device
                .CreateHeap(&desc, &mut heap)
                .map_err(|e| map_win32_error("CreateHeap(transient placed)", e))?;
        }
        let heap = heap.ok_or_else(|| GpuError::OutOfMemory {
            message: String::from("CreateHeap returned null"),
        })?;
        Ok(Arc::new(Self {
            heap,
            free_ranges: Mutex::new(RangeAllocator::new(0, aligned_size)),
        }))
    }

    fn alloc(&self, size: u64, alignment: u64) -> Option<u64> {
        self.free_ranges
            .lock()
            .expect("placed slab lock")
            .alloc(size, alignment)
    }

    fn free(&self, offset: u64, size: u64) {
        self.free_ranges
            .lock()
            .expect("placed slab lock")
            .free(offset, size);
    }
}

/// 指向底层 `PlacedHeapSlab` 一段偏移区间的租约；释放时自动归还物理区间。
pub(crate) struct PlacedSlabLease {
    pub(crate) slab: Arc<PlacedHeapSlab>,
    pub(crate) offset: u64,
    pub(crate) size: u64,
}

impl Drop for PlacedSlabLease {
    fn drop(&mut self) {
        self.slab.free(self.offset, self.size);
    }
}

/// 瞬态 Placed-Heap 纹理分配结果。
///
/// **字段销毁顺序不变式（严禁调换）**：`resource` 必须在 `_lease` 之前释放，
/// 保证 `ID3D12Resource` 严格先于所属 `ID3D12Heap` 与物理区间归还被销毁。
pub(crate) struct PlacedTextureAllocation {
    pub(crate) resource: ID3D12Resource,
    pub(crate) _lease: PlacedSlabLease,
    pub(crate) key: TransientTextureKey,
    pub(crate) role: TransientResourceRole,
    pub(crate) heap_class: TransientHeapClass,
    pub(crate) byte_size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TransientTextureKey {
    pub(crate) dimension: TextureDimension,
    pub(crate) size: Extent3d,
    pub(crate) mip_level_count: u32,
    pub(crate) format: TextureFormat,
    pub(crate) usage: TextureUsages,
}

struct PooledPlacedTexture {
    alloc: PlacedTextureAllocation,
    last_state: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
    retire_after_fence: u64,
}

/// 严格按 `D3D12_RESOURCE_HEAP_TIER_1` 三类互斥堆隔离管理的瞬态 Placed-Heap 资源池。
pub(crate) struct TransientPlacedHeapPool {
    slab_min_bytes: u64,
    buffers_only: Vec<Arc<PlacedHeapSlab>>,
    non_rt_ds_textures_only: Vec<Arc<PlacedHeapSlab>>,
    rt_ds_textures_only: Vec<Arc<PlacedHeapSlab>>,
    idle_textures: HashMap<TransientTextureKey, Vec<PooledPlacedTexture>>,
    active_count: usize,
    active_bytes: u64,
    aliasing_barriers_issued: u64,
}

impl TransientPlacedHeapPool {
    pub(crate) fn new(suballocated_block_bytes: (u64, u64)) -> Self {
        let min_b = suballocated_block_bytes
            .0
            .max(D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64);
        Self {
            slab_min_bytes: min_b,
            buffers_only: Vec::new(),
            non_rt_ds_textures_only: Vec::new(),
            rt_ds_textures_only: Vec::new(),
            idle_textures: HashMap::new(),
            active_count: 0,
            active_bytes: 0,
            aliasing_barriers_issued: 0,
        }
    }

    pub(crate) fn acquire_texture(
        &mut self,
        device: &ID3D12Device,
        role: TransientResourceRole,
        key: TransientTextureKey,
        completed_fence: u64,
    ) -> Result<
        (
            PlacedTextureAllocation,
            windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
            bool,
        ),
        GpuError,
    > {
        let heap_class = role.heap_class();

        // 优先从空闲池复用同规格 Placed 纹理，并原样恢复该 `ID3D12Resource` 释放前的真实 D3D12 资源状态。
        if let Some(bucket) = self.idle_textures.get_mut(&key)
            && let Some(pos) = bucket
                .iter()
                .position(|entry| entry.alloc.heap_class == heap_class)
        {
            let mut entry = bucket.swap_remove(pos);
            if bucket.is_empty() {
                self.idle_textures.remove(&key);
            }
            entry.alloc.role = role;
            self.active_count += 1;
            self.active_bytes = self.active_bytes.saturating_add(entry.alloc.byte_size);
            return Ok((entry.alloc, entry.last_state, true));
        }

        // 若没有精确命中规格，先释放已完成 GPU 围栏的其他规格空闲 Placed 纹理以复用同一 `ID3D12Heap` 物理区间。
        self.reclaim_completed_idle_for_class(heap_class, completed_fence);

        let d3d_desc = build_texture_resource_desc(
            key.dimension,
            key.size,
            key.mip_level_count,
            key.format,
            key.usage,
        );
        // SAFETY: `device` 有效，查询该纹理所需的精确对齐与物理字节大小。
        let alloc_info = unsafe { device.GetResourceAllocationInfo(0, &[d3d_desc]) };
        if alloc_info.SizeInBytes == u64::MAX || alloc_info.SizeInBytes == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "D3D12 GetResourceAllocationInfo rejected transient texture {:?} {}x{}",
                    key.format, key.size.width, key.size.height
                ),
            });
        }
        let align = alloc_info
            .Alignment
            .max(D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64);
        let size = alloc_info.SizeInBytes;

        let slab_list = self.slabs_mut(heap_class);
        let mut chosen = None;
        for slab in slab_list.iter() {
            if let Some(offset) = slab.alloc(size, align) {
                chosen = Some((Arc::clone(slab), offset));
                break;
            }
        }
        let (slab, offset) = match chosen {
            Some(pair) => pair,
            None => {
                let slab_size = size.max(self.slab_min_bytes);
                let new_slab = PlacedHeapSlab::new(device, heap_class, slab_size)?;
                let offset = new_slab
                    .alloc(size, align)
                    .ok_or_else(|| GpuError::OutOfMemory {
                        message: String::from("newly created placed heap slab failed allocation"),
                    })?;
                self.slabs_mut(heap_class).push(Arc::clone(&new_slab));
                (new_slab, offset)
            }
        };

        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: `slab.heap` 的 `D3D12_HEAP_FLAGS` 与 `d3d_desc` 严格同属 `heap_class`，
        // `[offset, offset + size)` 对齐且完全落在堆范围内。
        let create_res = unsafe {
            device.CreatePlacedResource(
                &slab.heap,
                offset,
                &d3d_desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut resource,
            )
        };
        if let Err(err) = create_res {
            slab.free(offset, size);
            return Err(map_win32_error("CreatePlacedResource", err));
        }
        let resource = match resource {
            Some(r) => r,
            None => {
                slab.free(offset, size);
                return Err(GpuError::OutOfMemory {
                    message: String::from("CreatePlacedResource returned null"),
                });
            }
        };

        self.active_count += 1;
        self.active_bytes = self.active_bytes.saturating_add(size);
        Ok((
            PlacedTextureAllocation {
                resource,
                _lease: PlacedSlabLease { slab, offset, size },
                key,
                role,
                heap_class,
                byte_size: size,
            },
            D3D12_RESOURCE_STATE_COMMON,
            false,
        ))
    }

    pub(crate) fn release_texture(
        &mut self,
        alloc: PlacedTextureAllocation,
        last_state: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
        retire_after_fence: u64,
    ) {
        self.active_count = self.active_count.saturating_sub(1);
        self.active_bytes = self.active_bytes.saturating_sub(alloc.byte_size);
        let key = alloc.key;
        self.idle_textures
            .entry(key)
            .or_default()
            .push(PooledPlacedTexture {
                alloc,
                last_state,
                retire_after_fence,
            });
    }

    pub(crate) fn record_aliasing_barriers(&mut self, count: u64) {
        self.aliasing_barriers_issued = self.aliasing_barriers_issued.saturating_add(count);
    }

    pub(crate) fn stats(&self) -> TransientPoolStats {
        let mut pooled_count = 0usize;
        let mut pooled_bytes = 0u64;
        for bucket in self.idle_textures.values() {
            pooled_count += bucket.len();
            for entry in bucket {
                pooled_bytes = pooled_bytes.saturating_add(entry.alloc.byte_size);
            }
        }
        TransientPoolStats {
            active_textures: self.active_count,
            pooled_textures: pooled_count,
            estimated_bytes: self.active_bytes.saturating_add(pooled_bytes),
            aliasing_barriers_issued: self.aliasing_barriers_issued,
        }
    }

    /// 设备空闲销毁前先释放所有空闲 `ID3D12Resource`，再释放全部 `ID3D12Heap`，确保严格子先于父析构。
    pub(crate) fn clear_all(&mut self) {
        self.idle_textures.clear();
        self.buffers_only.clear();
        self.non_rt_ds_textures_only.clear();
        self.rt_ds_textures_only.clear();
    }

    fn reclaim_completed_idle_for_class(
        &mut self,
        class: TransientHeapClass,
        completed_fence: u64,
    ) {
        if completed_fence == u64::MAX {
            return;
        }
        self.idle_textures.retain(|_, bucket| {
            bucket.retain(|entry| {
                !(entry.alloc.heap_class == class && entry.retire_after_fence <= completed_fence)
            });
            !bucket.is_empty()
        });
    }

    fn slabs_mut(&mut self, class: TransientHeapClass) -> &mut Vec<Arc<PlacedHeapSlab>> {
        match class {
            TransientHeapClass::BuffersOnly => &mut self.buffers_only,
            TransientHeapClass::NonRtDsTexturesOnly => &mut self.non_rt_ds_textures_only,
            TransientHeapClass::RtDsTexturesOnly => &mut self.rt_ds_textures_only,
        }
    }
}

/// 构造 D3D12 纹理资源描述（由常规纹理与 Placed-Heap 瞬态纹理共用单一真源）。
pub(crate) fn build_texture_resource_desc(
    dimension: TextureDimension,
    size: Extent3d,
    mip_level_count: u32,
    format: TextureFormat,
    usage: TextureUsages,
) -> D3D12_RESOURCE_DESC {
    let mut flags = D3D12_RESOURCE_FLAG_NONE;
    if usage.contains(TextureUsages::RENDER_ATTACHMENT) {
        if format.is_depth() {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        } else {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
        }
    }
    if usage.contains(TextureUsages::STORAGE_BINDING) {
        flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    }
    // D3D12 规定 `DENY_SHADER_RESOURCE` 仅可与 `ALLOW_DEPTH_STENCIL` 成对出现。
    if format.is_depth()
        && usage.contains(TextureUsages::RENDER_ATTACHMENT)
        && !usage.contains(TextureUsages::TEXTURE_BINDING)
    {
        flags |= D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
    }

    D3D12_RESOURCE_DESC {
        Dimension: to_d3d12_dimension(dimension),
        Alignment: 0,
        Width: u64::from(size.width),
        Height: size.height,
        DepthOrArraySize: size.depth_or_array_layers as u16,
        MipLevels: mip_level_count as u16,
        Format: to_dxgi_resource_format(format, usage),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
    }
}

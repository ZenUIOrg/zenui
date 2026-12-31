//! `Dx12Device` 绑定组与图形/计算管线（PSO）创建、DXBC 零售校验门禁与 `ID3D12PipelineLibrary1` 缓存接入。

use std::collections::HashMap;
use std::ptr;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_BUFFER_UAV,
    D3D12_BUFFER_UAV_FLAG_RAW, D3D12_COMPUTE_PIPELINE_STATE_DESC,
    D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF, D3D12_CONSTANT_BUFFER_VIEW_DESC,
    D3D12_CULL_MODE_NONE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_FILL_MODE_SOLID,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
    D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC,
    D3D12_PIPELINE_STATE_FLAG_NONE, D3D12_RASTERIZER_DESC, D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATES, D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER, D3D12_SRV_DIMENSION_TEXTURE2D,
    D3D12_SRV_DIMENSION_TEXTURE3D, D3D12_TEX2D_SRV, D3D12_TEX3D_SRV, D3D12_UAV_DIMENSION_BUFFER,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::core::s;
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotResource, BindingSlotKind, BlendMode, BufferUsages,
    ComputePipelineDescriptor, ComputePipelineId, GpuError, RenderPipelineDescriptor,
    RenderPipelineId, ShaderSourcePayload, TextureDimension, TextureFormat, TextureUsages,
    VertexStepMode, compute_sha256, format_sha256_hex, validate_dxbc_container,
};

use crate::conv::{
    map_win32_error, to_d3d12_depth_stencil, to_d3d12_rt_blend, to_d3d12_topology,
    to_dxgi_srv_format, to_dxgi_vertex_format, to_dxgi_view_format,
};
use crate::device::{
    BoundResourceRef, Dx12BindGroup, Dx12ComputePipeline, Dx12Device, Dx12RenderPipeline,
    DynamicUboBinding, MAX_COLOR_TARGETS, MAX_VERTEX_ATTRIBUTES, MAX_VERTEX_BUFFERS, RetiredEntry,
};
use crate::recorder::TrackedResourceKind;
use crate::root_sig::{Dx12BindSlotLayout, MAX_BIND_GROUPS, layout_fingerprint};
use crate::{emit_startup_trace_span, startup_trace_enabled};

impl Dx12Device {
    pub(crate) fn create_bind_group_impl(
        &self,
        desc: &BindGroupDescriptor<'_>,
    ) -> Result<BindGroupId, GpuError> {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);

        let layout = st
            .bind_slot_layouts
            .get(&desc.layout.raw())
            .cloned()
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown bind slot layout id {}", desc.layout.raw()),
            })?;

        if desc.entries.len() != layout.entries.len() {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "bind group entry count {} does not match layout entry count {}",
                    desc.entries.len(),
                    layout.entries.len()
                ),
            });
        }

        let mut by_binding: HashMap<u32, BindSlotResource> =
            HashMap::with_capacity(desc.entries.len());
        for entry in desc.entries {
            if by_binding.insert(entry.binding, entry.resource).is_some() {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("duplicate binding {} in BindGroupDescriptor", entry.binding),
                });
            }
        }

        // 先校验所有槽位资源类型、句柄有效性与边界，全部通过后再分配描述符区间（失败零泄漏）。
        let mut dynamic_ubos = Vec::with_capacity(layout.dynamic_uniform_entries.len());
        let mut referenced_resources = Vec::new();
        let mut sampled_textures = Vec::new();

        enum ResolvedTableEntry {
            Cbv {
                gpu_va: u64,
                size_bytes: u32,
            },
            RawSrv {
                resource: ID3D12Resource,
                first_element: u64,
                num_elements: u32,
            },
            RawUav {
                resource: ID3D12Resource,
                first_element: u64,
                num_elements: u32,
            },
            Tex2dSrv {
                resource: ID3D12Resource,
                format: TextureFormat,
                mip_levels: u32,
            },
            Tex3dSrv {
                resource: ID3D12Resource,
                format: TextureFormat,
                mip_levels: u32,
            },
        }
        let mut resolved_table = Vec::with_capacity(layout.table_entries.len());
        let tex_srv_state = D3D12_RESOURCE_STATES(
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0
                | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
        );

        for layout_entry in &layout.entries {
            let Some(&res) = by_binding.get(&layout_entry.binding) else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "missing binding {} in BindGroupDescriptor",
                        layout_entry.binding
                    ),
                });
            };
            match (layout_entry.kind, res) {
                (
                    BindingSlotKind::UniformBuffer {
                        dynamic_offset,
                        min_size,
                    },
                    BindSlotResource::Buffer {
                        buffer,
                        offset,
                        size,
                    },
                ) => {
                    let Some(buf) = st.buffers.get(&buffer.raw()) else {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!("unknown uniform buffer id {}", buffer.raw()),
                        });
                    };
                    if !buf.usage.contains(BufferUsages::UNIFORM) {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from("bound buffer lacks UNIFORM usage"),
                        });
                    }
                    if !offset.is_multiple_of(256) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "uniform buffer offset {offset} must be 256-byte aligned"
                            ),
                        });
                    }
                    if offset > buf.logical_size {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from("uniform buffer offset exceeds buffer size"),
                        });
                    }
                    let win = size.unwrap_or(buf.logical_size - offset);
                    if win == 0
                        || offset.checked_add(win).is_none_or(|e| e > buf.logical_size)
                        || win < min_size
                    {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "uniform buffer slice {offset}..+{win} invalid for size {} / min_size {min_size}",
                                buf.logical_size
                            ),
                        });
                    }
                    if dynamic_offset {
                        dynamic_ubos.push(DynamicUboBinding {
                            buffer_id: buffer,
                            resource: buf.resource.clone(),
                            gpu_va: buf.gpu_va,
                            base_offset: offset,
                            window_size: win,
                            buffer_logical_size: buf.logical_size,
                            is_fixed_state: buf.is_fixed_state,
                        });
                    } else {
                        let cbv_size = win
                            .checked_next_multiple_of(256)
                            .and_then(|s| u32::try_from(s).ok())
                            .ok_or_else(|| GpuError::InvalidDescriptor {
                                message: String::from("CBV size exceeds D3D12 u32 limit"),
                            })?;
                        if offset + u64::from(cbv_size) > buf.allocated_size {
                            return Err(GpuError::InvalidDescriptor {
                                message: String::from(
                                    "CBV aligned window exceeds allocated buffer",
                                ),
                            });
                        }
                        resolved_table.push(ResolvedTableEntry::Cbv {
                            gpu_va: buf.gpu_va + offset,
                            size_bytes: cbv_size,
                        });
                        referenced_resources.push(BoundResourceRef {
                            kind: TrackedResourceKind::Buffer(buffer),
                            resource: buf.resource.clone(),
                            needed_state: D3D12_RESOURCE_STATE_GENERIC_READ,
                            is_fixed_state: buf.is_fixed_state,
                        });
                    }
                }
                (
                    BindingSlotKind::ReadOnlyStorageBuffer { min_size },
                    BindSlotResource::Buffer {
                        buffer,
                        offset,
                        size,
                    },
                ) => {
                    let Some(buf) = st.buffers.get(&buffer.raw()) else {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!("unknown storage buffer id {}", buffer.raw()),
                        });
                    };
                    if !buf.usage.contains(BufferUsages::STORAGE) {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from("bound buffer lacks STORAGE usage"),
                        });
                    }
                    if !offset.is_multiple_of(u64::from(D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT))
                        || offset > buf.logical_size
                    {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "storage buffer RAW SRV offset {offset} must be {D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT}-byte aligned and within {}",
                                buf.logical_size
                            ),
                        });
                    }
                    let win = size.unwrap_or(buf.logical_size - offset);
                    if win == 0
                        || !win.is_multiple_of(4)
                        || offset.checked_add(win).is_none_or(|e| e > buf.logical_size)
                        || win < min_size
                    {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "storage buffer slice {offset}..+{win} invalid for size {} / min_size {min_size}",
                                buf.logical_size
                            ),
                        });
                    }
                    let num_elements =
                        u32::try_from(win / 4).map_err(|_| GpuError::InvalidDescriptor {
                            message: String::from(
                                "storage buffer RAW SRV element count exceeds u32",
                            ),
                        })?;
                    resolved_table.push(ResolvedTableEntry::RawSrv {
                        resource: buf.resource.clone(),
                        first_element: offset / 4,
                        num_elements,
                    });
                    referenced_resources.push(BoundResourceRef {
                        kind: TrackedResourceKind::Buffer(buffer),
                        resource: buf.resource.clone(),
                        needed_state: D3D12_RESOURCE_STATE_GENERIC_READ,
                        is_fixed_state: buf.is_fixed_state,
                    });
                }
                (
                    BindingSlotKind::StorageBuffer { min_size },
                    BindSlotResource::Buffer {
                        buffer,
                        offset,
                        size,
                    },
                ) => {
                    let Some(buf) = st.buffers.get(&buffer.raw()) else {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!("unknown storage buffer id {}", buffer.raw()),
                        });
                    };
                    if !buf.usage.contains(BufferUsages::STORAGE) || buf.is_fixed_state {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from(
                                "read-write storage buffer requires default-heap STORAGE usage",
                            ),
                        });
                    }
                    if !offset.is_multiple_of(u64::from(D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT))
                        || offset > buf.logical_size
                    {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "storage buffer RAW UAV offset {offset} must be {D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT}-byte aligned and within {}",
                                buf.logical_size
                            ),
                        });
                    }
                    let win = size.unwrap_or(buf.logical_size - offset);
                    if win == 0
                        || !win.is_multiple_of(4)
                        || offset.checked_add(win).is_none_or(|e| e > buf.logical_size)
                        || win < min_size
                    {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "storage buffer UAV slice {offset}..+{win} invalid for size {} / min_size {min_size}",
                                buf.logical_size
                            ),
                        });
                    }
                    let num_elements =
                        u32::try_from(win / 4).map_err(|_| GpuError::InvalidDescriptor {
                            message: String::from(
                                "storage buffer RAW UAV element count exceeds u32",
                            ),
                        })?;
                    resolved_table.push(ResolvedTableEntry::RawUav {
                        resource: buf.resource.clone(),
                        first_element: offset / 4,
                        num_elements,
                    });
                    referenced_resources.push(BoundResourceRef {
                        kind: TrackedResourceKind::Buffer(buffer),
                        resource: buf.resource.clone(),
                        needed_state: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        is_fixed_state: false,
                    });
                }
                (BindingSlotKind::Texture2d { .. }, BindSlotResource::TextureView(view_id)) => {
                    let Some(view) = st.texture_views.get(&view_id.raw()) else {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!("unknown texture view id {}", view_id.raw()),
                        });
                    };
                    if !st.textures.contains_key(&view.texture_id.raw()) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "texture view {} backing texture {} has been destroyed",
                                view_id.raw(),
                                view.texture_id.raw()
                            ),
                        });
                    }
                    if !view.usage.contains(TextureUsages::TEXTURE_BINDING) {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from("bound texture view lacks TEXTURE_BINDING usage"),
                        });
                    }
                    if view.dimension != TextureDimension::D2 {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from("expected 2D texture view for Texture2d slot"),
                        });
                    }
                    resolved_table.push(ResolvedTableEntry::Tex2dSrv {
                        resource: view.resource.clone(),
                        format: view.format,
                        mip_levels: view.mip_level_count,
                    });
                    sampled_textures.push(view.texture_id);
                    referenced_resources.push(BoundResourceRef {
                        kind: TrackedResourceKind::Texture(view.texture_id),
                        resource: view.resource.clone(),
                        needed_state: tex_srv_state,
                        is_fixed_state: false,
                    });
                }
                (BindingSlotKind::Texture3d { .. }, BindSlotResource::TextureView(view_id)) => {
                    let Some(view) = st.texture_views.get(&view_id.raw()) else {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!("unknown texture view id {}", view_id.raw()),
                        });
                    };
                    if !st.textures.contains_key(&view.texture_id.raw()) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "3D texture view {} backing texture {} has been destroyed",
                                view_id.raw(),
                                view.texture_id.raw()
                            ),
                        });
                    }
                    if !view.usage.contains(TextureUsages::TEXTURE_BINDING) {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from(
                                "bound 3D texture view lacks TEXTURE_BINDING usage",
                            ),
                        });
                    }
                    if view.dimension != TextureDimension::D3 {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from("expected 3D texture view for Texture3d slot"),
                        });
                    }
                    resolved_table.push(ResolvedTableEntry::Tex3dSrv {
                        resource: view.resource.clone(),
                        format: view.format,
                        mip_levels: view.mip_level_count,
                    });
                    sampled_textures.push(view.texture_id);
                    referenced_resources.push(BoundResourceRef {
                        kind: TrackedResourceKind::Texture(view.texture_id),
                        resource: view.resource.clone(),
                        needed_state: tex_srv_state,
                        is_fixed_state: false,
                    });
                }
                (BindingSlotKind::Sampler, BindSlotResource::Sampler(sampler_id)) => {
                    if !st.samplers.contains_key(&sampler_id.raw()) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!("unknown sampler id {}", sampler_id.raw()),
                        });
                    }
                }
                _ => {
                    return Err(GpuError::InvalidDescriptor {
                        message: format!(
                            "resource kind mismatch at binding {} in BindGroupDescriptor",
                            layout_entry.binding
                        ),
                    });
                }
            }
        }

        let table_count = layout.table_descriptor_count();
        let (table_slot_start, table_gpu_handle) = if table_count > 0 {
            let start =
                st.cbv_srv_pool
                    .alloc(table_count)
                    .ok_or_else(|| GpuError::OutOfMemory {
                        message: String::from(
                            "D3D12 shader-visible CBV/SRV descriptor heap exhausted",
                        ),
                    })?;
            for (idx, item) in resolved_table.into_iter().enumerate() {
                let cpu = st.cbv_srv_pool.cpu_handle(start + idx as u32);
                match item {
                    ResolvedTableEntry::Cbv { gpu_va, size_bytes } => {
                        let cbv = D3D12_CONSTANT_BUFFER_VIEW_DESC {
                            BufferLocation: gpu_va,
                            SizeInBytes: size_bytes,
                        };
                        // SAFETY: `gpu_va` 与 `size_bytes` 已按 256 字节对齐且处于有效缓冲范围内。
                        unsafe {
                            self.inner.device.CreateConstantBufferView(Some(&cbv), cpu);
                        }
                    }
                    ResolvedTableEntry::RawSrv {
                        resource,
                        first_element,
                        num_elements,
                    } => {
                        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                            Format: DXGI_FORMAT_R32_TYPELESS,
                            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                                Buffer: D3D12_BUFFER_SRV {
                                    FirstElement: first_element,
                                    NumElements: num_elements,
                                    StructureByteStride: 0,
                                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                                },
                            },
                        };
                        // SAFETY: 创建与 HLSL `ByteAddressBuffer` 精确对齐的 RAW SRV。
                        unsafe {
                            self.inner
                                .device
                                .CreateShaderResourceView(&resource, Some(&srv), cpu);
                        }
                    }
                    ResolvedTableEntry::RawUav {
                        resource,
                        first_element,
                        num_elements,
                    } => {
                        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                            Format: DXGI_FORMAT_R32_TYPELESS,
                            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                                Buffer: D3D12_BUFFER_UAV {
                                    FirstElement: first_element,
                                    NumElements: num_elements,
                                    StructureByteStride: 0,
                                    CounterOffsetInBytes: 0,
                                    Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                                },
                            },
                        };
                        // SAFETY: 创建与 HLSL `RWByteAddressBuffer` 精确对齐的 RAW UAV。
                        unsafe {
                            self.inner.device.CreateUnorderedAccessView(
                                &resource,
                                None,
                                Some(&uav),
                                cpu,
                            );
                        }
                    }
                    ResolvedTableEntry::Tex2dSrv {
                        resource,
                        format,
                        mip_levels,
                    } => {
                        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                            Format: to_dxgi_srv_format(format),
                            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                                Texture2D: D3D12_TEX2D_SRV {
                                    MostDetailedMip: 0,
                                    MipLevels: mip_levels,
                                    PlaneSlice: 0,
                                    ResourceMinLODClamp: 0.0,
                                },
                            },
                        };
                        // SAFETY: 纹理具备 `TEXTURE_BINDING` 用途，写入 2D SRV 槽位合法。
                        unsafe {
                            self.inner
                                .device
                                .CreateShaderResourceView(&resource, Some(&srv), cpu);
                        }
                    }
                    ResolvedTableEntry::Tex3dSrv {
                        resource,
                        format,
                        mip_levels,
                    } => {
                        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                            Format: to_dxgi_srv_format(format),
                            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE3D,
                            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                                Texture3D: D3D12_TEX3D_SRV {
                                    MostDetailedMip: 0,
                                    MipLevels: mip_levels,
                                    ResourceMinLODClamp: 0.0,
                                },
                            },
                        };
                        // SAFETY: 3D 纹理具备 `TEXTURE_BINDING` 用途，写入 3D SRV 槽位合法。
                        unsafe {
                            self.inner
                                .device
                                .CreateShaderResourceView(&resource, Some(&srv), cpu);
                        }
                    }
                }
            }
            (start, st.cbv_srv_pool.gpu_handle(start))
        } else {
            (0, None)
        };

        let raw = self.alloc_raw_id();
        let fp = layout_fingerprint(&layout);
        st.bind_groups.insert(
            raw,
            Dx12BindGroup {
                layout_fingerprint: fp,
                table_slot_start,
                table_slot_count: table_count,
                table_gpu_handle,
                dynamic_ubos,
                referenced_resources,
                sampled_textures,
            },
        );
        Ok(BindGroupId::from_raw(raw).expect("non-zero id"))
    }

    pub(crate) fn destroy_bind_group_impl(&self, id: BindGroupId) {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        if let Some(bg) = st.bind_groups.remove(&id.raw()) {
            let resources: Vec<ID3D12Resource> = bg
                .referenced_resources
                .into_iter()
                .map(|r| r.resource)
                .chain(bg.dynamic_ubos.into_iter().map(|u| u.resource))
                .collect();
            st.retire_or_defer(RetiredEntry {
                retire_after_fence: 0,
                resources,
                pipelines: Vec::new(),
                mapped_chunks: Vec::new(),
                cbv_srv_range: (bg.table_slot_count > 0)
                    .then_some((bg.table_slot_start, bg.table_slot_count)),
                rtv_slot: None,
                dsv_slot: None,
                sampler_slot: None,
            });
        }
    }

    pub(crate) fn create_render_pipeline_impl(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError> {
        let (vs_dxil, vs_precomputed_sha, ps_dxil, ps_precomputed_sha) =
            extract_graphics_dxil(desc.shader.source)?;
        // 硬门禁：创建 PSO 前严格校验 DXBC 容器结构与零售校验和，明令拒收 BYPASS / 篡改字节码。
        let vs_info =
            validate_dxbc_container(vs_dxil).map_err(|e| GpuError::ShaderBundleInvalid {
                message: format!("vertex DXIL rejected: {e}"),
            })?;
        let ps_info = if let Some(ps) = ps_dxil {
            Some(
                validate_dxbc_container(ps).map_err(|e| GpuError::ShaderBundleInvalid {
                    message: format!("fragment DXIL rejected: {e}"),
                })?,
            )
        } else {
            None
        };

        if desc.bind_slot_layouts.len() > MAX_BIND_GROUPS {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "bind_slot_layouts count {} exceeds max {MAX_BIND_GROUPS}",
                    desc.bind_slot_layouts.len()
                ),
            });
        }
        if desc.color_targets.len() > MAX_COLOR_TARGETS {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "color_targets count {} exceeds D3D12 max {MAX_COLOR_TARGETS}",
                    desc.color_targets.len()
                ),
            });
        }
        if desc.color_targets.is_empty() && desc.depth_stencil.is_none() {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "render pipeline must specify color_targets or depth_stencil",
                ),
            });
        }
        if desc.vertex_buffers.len() > MAX_VERTEX_BUFFERS {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "vertex_buffers count {} exceeds max {MAX_VERTEX_BUFFERS}",
                    desc.vertex_buffers.len()
                ),
            });
        }

        let mut uses_dual_source_lcd = false;
        for target in desc.color_targets {
            if target.format.is_depth() {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("depth format {:?} cannot be a color target", target.format),
                });
            }
            if matches!(target.blend, BlendMode::DualSourceLcd) {
                uses_dual_source_lcd = true;
            }
        }
        if uses_dual_source_lcd && desc.color_targets.len() != 1 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("DualSourceLcd requires exactly 1 color target"),
            });
        }
        if let Some(ds) = desc.depth_stencil
            && !ds.format.is_depth()
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!("depth_stencil format {:?} is not a depth format", ds.format),
            });
        }

        // 构造输入布局并校验属性偏移加法不溢出、无重复 location。
        let mut input_elements = Vec::new();
        let mut vertex_strides = Vec::with_capacity(desc.vertex_buffers.len());
        let mut seen_locations = Vec::new();
        for (slot_idx, vb) in desc.vertex_buffers.iter().enumerate() {
            let stride =
                u32::try_from(vb.array_stride).map_err(|_| GpuError::InvalidDescriptor {
                    message: format!("vertex buffer {slot_idx} stride exceeds u32"),
                })?;
            vertex_strides.push(stride);
            let (slot_class, step_rate) = match vb.step_mode {
                VertexStepMode::Vertex => (D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, 0),
                VertexStepMode::Instance => (D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA, 1),
            };
            for attr in vb.attributes {
                if seen_locations.contains(&attr.shader_location) {
                    return Err(GpuError::InvalidDescriptor {
                        message: format!(
                            "duplicate vertex attribute shader_location {}",
                            attr.shader_location
                        ),
                    });
                }
                seen_locations.push(attr.shader_location);
                let (dxgi_fmt, elem_size) = to_dxgi_vertex_format(attr.format);
                let end = attr.offset.checked_add(elem_size).ok_or_else(|| {
                    GpuError::InvalidDescriptor {
                        message: String::from("vertex attribute offset + size u64 overflow"),
                    }
                })?;
                let aligned_offset =
                    u32::try_from(attr.offset).map_err(|_| GpuError::InvalidDescriptor {
                        message: String::from("vertex attribute offset exceeds u32"),
                    })?;
                if end > u64::from(u32::MAX) {
                    return Err(GpuError::InvalidDescriptor {
                        message: String::from("vertex attribute end offset exceeds u32"),
                    });
                }
                input_elements.push(D3D12_INPUT_ELEMENT_DESC {
                    SemanticName: s!("LOC"),
                    SemanticIndex: attr.shader_location,
                    Format: dxgi_fmt,
                    InputSlot: slot_idx as u32,
                    AlignedByteOffset: aligned_offset,
                    InputSlotClass: slot_class,
                    InstanceDataStepRate: step_rate,
                });
            }
        }
        if input_elements.len() > MAX_VERTEX_ATTRIBUTES {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "total vertex attributes {} exceeds max {MAX_VERTEX_ATTRIBUTES}",
                    input_elements.len()
                ),
            });
        }

        let root_sig = {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            let completed = self.completed_fence_value();
            st.poll_retirements(completed);

            let layouts: Vec<Dx12BindSlotLayout> = desc
                .bind_slot_layouts
                .iter()
                .map(|id| {
                    st.bind_slot_layouts.get(&id.raw()).cloned().ok_or_else(|| {
                        GpuError::InvalidDescriptor {
                            message: format!("unknown bind slot layout id {}", id.raw()),
                        }
                    })
                })
                .collect::<Result<_, _>>()?;
            let layout_refs: Vec<&Dx12BindSlotLayout> = layouts.iter().collect();
            st.root_sig_cache.get_or_create(
                &self.inner.device,
                &layout_refs,
                desc.root_constants_bytes,
                true,
            )?
        };
        // 主设备锁已在此释放：`CreateGraphicsPipelineState` 为自由线程安全 COM 调用，可多核并发编译。

        let (topo_type, ia_topo) = to_d3d12_topology(desc.topology);
        let mut blend_desc = D3D12_BLEND_DESC {
            AlphaToCoverageEnable: false.into(),
            IndependentBlendEnable: (desc.color_targets.len() > 1).into(),
            ..Default::default()
        };
        let mut rtv_formats = [DXGI_FORMAT_UNKNOWN; 8];
        let mut color_formats = Vec::with_capacity(desc.color_targets.len());
        for (i, target) in desc.color_targets.iter().enumerate() {
            blend_desc.RenderTarget[i] = to_d3d12_rt_blend(target.blend, target.write_mask);
            rtv_formats[i] = to_dxgi_view_format(target.format);
            color_formats.push(target.format);
        }

        let dsv_format = desc
            .depth_stencil
            .map(|d| to_dxgi_view_format(d.format))
            .unwrap_or(DXGI_FORMAT_UNKNOWN);

        let mut pso_desc_guard = GraphicsPsoDescGuard::new(D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root_sig.raw.clone())),
            VS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: vs_dxil.as_ptr().cast(),
                BytecodeLength: vs_dxil.len(),
            },
            PS: match ps_dxil {
                Some(ps) => D3D12_SHADER_BYTECODE {
                    pShaderBytecode: ps.as_ptr().cast(),
                    BytecodeLength: ps.len(),
                },
                None => D3D12_SHADER_BYTECODE::default(),
            },
            BlendState: blend_desc,
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF,
                ..Default::default()
            },
            DepthStencilState: to_d3d12_depth_stencil(desc.depth_stencil),
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: if input_elements.is_empty() {
                    ptr::null()
                } else {
                    input_elements.as_ptr()
                },
                NumElements: input_elements.len() as u32,
            },
            PrimitiveTopologyType: topo_type,
            NumRenderTargets: desc.color_targets.len() as u32,
            DSVFormat: dsv_format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_PIPELINE_STATE_FLAG_NONE,
            ..Default::default()
        });
        pso_desc_guard.desc.RTVFormats = rtv_formats;

        let pso_cache_name = compute_graphics_pso_name(
            &root_sig.hash,
            vs_dxil,
            vs_precomputed_sha,
            &vs_info.digest,
            ps_dxil,
            ps_precomputed_sha,
            ps_info.as_ref().map(|info| &info.digest),
            desc,
        );

        let trace = startup_trace_enabled();
        let t_pso = trace.then(std::time::Instant::now);
        let mut cache_hit = false;
        let pso_res = if let Some(hit) = self
            .inner
            .pso_runtime
            .load_graphics_pso(&pso_cache_name, &pso_desc_guard.desc)
        {
            cache_hit = true;
            Ok(hit)
        } else {
            // SAFETY: `pso_desc_guard` 在本作用域内保证字节码、输入布局与根签名均有效且无锁编译安全。
            let created = unsafe {
                self.inner
                    .device
                    .CreateGraphicsPipelineState(&pso_desc_guard.desc)
            };
            if let Ok(ref p) = created {
                self.inner
                    .pso_runtime
                    .store_pso_and_schedule(&pso_cache_name, p);
            }
            created
        };
        drop(pso_desc_guard);
        if let Some(t) = t_pso {
            let label = desc.label.unwrap_or("<unnamed>");
            let status = if cache_hit { "hit" } else { "miss" };
            emit_startup_trace_span(&format!("pso_graphics({label}, {status})"), t.elapsed());
        }

        let pso = pso_res.map_err(|e| map_win32_error("CreateGraphicsPipelineState", e))?;
        let raw = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        st.render_pipelines.insert(
            raw,
            Dx12RenderPipeline {
                pso,
                root_sig,
                topology: ia_topo,
                vertex_strides,
                color_formats,
                depth_format: desc.depth_stencil.map(|d| d.format),
                uses_dual_source_lcd,
            },
        );
        Ok(RenderPipelineId::from_raw(raw).expect("non-zero id"))
    }

    pub(crate) fn destroy_render_pipeline_impl(&self, id: RenderPipelineId) {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        if let Some(pipe) = st.render_pipelines.remove(&id.raw()) {
            st.retire_or_defer(RetiredEntry {
                retire_after_fence: 0,
                resources: Vec::new(),
                pipelines: vec![pipe.pso],
                mapped_chunks: Vec::new(),
                cbv_srv_range: None,
                rtv_slot: None,
                dsv_slot: None,
                sampler_slot: None,
            });
        }
    }

    pub(crate) fn create_compute_pipeline_impl(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError> {
        let (cs_dxil, cs_precomputed_sha) = extract_compute_dxil(desc.shader.source)?;
        let cs_info =
            validate_dxbc_container(cs_dxil).map_err(|e| GpuError::ShaderBundleInvalid {
                message: format!("compute DXIL rejected: {e}"),
            })?;

        let root_sig = {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            let completed = self.completed_fence_value();
            st.poll_retirements(completed);

            let layouts: Vec<Dx12BindSlotLayout> = desc
                .bind_slot_layouts
                .iter()
                .map(|id| {
                    st.bind_slot_layouts.get(&id.raw()).cloned().ok_or_else(|| {
                        GpuError::InvalidDescriptor {
                            message: format!("unknown bind slot layout id {}", id.raw()),
                        }
                    })
                })
                .collect::<Result<_, _>>()?;
            let layout_refs: Vec<&Dx12BindSlotLayout> = layouts.iter().collect();
            st.root_sig_cache.get_or_create(
                &self.inner.device,
                &layout_refs,
                desc.root_constants_bytes,
                false,
            )?
        };
        // 主设备锁已释放：允许计算 PSO 与图形 PSO 多核并发编译。

        let pso_desc_guard = ComputePsoDescGuard::new(D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root_sig.raw.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: cs_dxil.as_ptr().cast(),
                BytecodeLength: cs_dxil.len(),
            },
            NodeMask: 0,
            Flags: D3D12_PIPELINE_STATE_FLAG_NONE,
            ..Default::default()
        });
        let cache_name =
            compute_compute_pso_name(&root_sig.hash, cs_dxil, cs_precomputed_sha, &cs_info.digest);
        let trace = startup_trace_enabled();
        let t_pso = trace.then(std::time::Instant::now);
        let mut cache_hit = false;
        let pso_res = if let Some(hit) = self
            .inner
            .pso_runtime
            .load_compute_pso(&cache_name, &pso_desc_guard.desc)
        {
            cache_hit = true;
            Ok(hit)
        } else {
            // SAFETY: `pso_desc_guard` 在本作用域内保证字节码与根签名有效且无锁编译安全。
            let created = unsafe {
                self.inner
                    .device
                    .CreateComputePipelineState(&pso_desc_guard.desc)
            };
            if let Ok(ref p) = created {
                self.inner
                    .pso_runtime
                    .store_pso_and_schedule(&cache_name, p);
            }
            created
        };
        drop(pso_desc_guard);
        if let Some(t) = t_pso {
            let label = desc.label.unwrap_or("<unnamed>");
            let status = if cache_hit { "hit" } else { "miss" };
            emit_startup_trace_span(&format!("pso_compute({label}, {status})"), t.elapsed());
        }

        let pso = pso_res.map_err(|e| map_win32_error("CreateComputePipelineState", e))?;
        let raw = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        st.compute_pipelines
            .insert(raw, Dx12ComputePipeline { pso, root_sig });
        Ok(ComputePipelineId::from_raw(raw).expect("non-zero id"))
    }

    pub(crate) fn destroy_compute_pipeline_impl(&self, id: ComputePipelineId) {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        if let Some(pipe) = st.compute_pipelines.remove(&id.raw()) {
            st.retire_or_defer(RetiredEntry {
                retire_after_fence: 0,
                resources: Vec::new(),
                pipelines: vec![pipe.pso],
                mapped_chunks: Vec::new(),
                cbv_srv_range: None,
                rtv_slot: None,
                dsv_slot: None,
                sampler_slot: None,
            });
        }
    }
}

/// 异常安全释放 `D3D12_GRAPHICS_PIPELINE_STATE_DESC::pRootSignature` 的 RAII 守卫，
/// 保证在提前返回或 panic 路径上零 COM 引用泄漏。
struct GraphicsPsoDescGuard<'a> {
    desc: D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    _borrow: std::marker::PhantomData<&'a ()>,
}

impl GraphicsPsoDescGuard<'_> {
    fn new(desc: D3D12_GRAPHICS_PIPELINE_STATE_DESC) -> Self {
        Self {
            desc,
            _borrow: std::marker::PhantomData,
        }
    }
}

impl Drop for GraphicsPsoDescGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: `pRootSignature` 由本守卫构造时独占包装为 `ManuallyDrop`，此处精确释放一次。
        unsafe { std::mem::ManuallyDrop::drop(&mut self.desc.pRootSignature) };
    }
}

/// 异常安全释放 `D3D12_COMPUTE_PIPELINE_STATE_DESC::pRootSignature` 的 RAII 守卫。
struct ComputePsoDescGuard<'a> {
    desc: D3D12_COMPUTE_PIPELINE_STATE_DESC,
    _borrow: std::marker::PhantomData<&'a ()>,
}

impl ComputePsoDescGuard<'_> {
    fn new(desc: D3D12_COMPUTE_PIPELINE_STATE_DESC) -> Self {
        Self {
            desc,
            _borrow: std::marker::PhantomData,
        }
    }
}

impl Drop for ComputePsoDescGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: `pRootSignature` 由本守卫构造时独占包装为 `ManuallyDrop`，此处精确释放一次。
        unsafe { std::mem::ManuallyDrop::drop(&mut self.desc.pRootSignature) };
    }
}

type GraphicsDxilParts<'a> = (
    &'a [u8],
    Option<[u8; 32]>,
    Option<&'a [u8]>,
    Option<[u8; 32]>,
);

fn extract_graphics_dxil(
    source: ShaderSourcePayload<'_>,
) -> Result<GraphicsDxilParts<'_>, GpuError> {
    match source {
        ShaderSourcePayload::DxilGraphics { vertex, fragment } => {
            Ok((vertex, None, fragment, None))
        }
        ShaderSourcePayload::Aot(aot) => {
            let vs = aot.dxil_vs.ok_or_else(|| GpuError::ShaderBundleInvalid {
                message: format!(
                    "AOT shader `{}` missing Windows DXIL vertex bytecode",
                    aot.name
                ),
            })?;
            Ok((vs, aot.dxil_vs_sha256, aot.dxil_ps, aot.dxil_ps_sha256))
        }
        _ => Err(GpuError::ShaderBundleInvalid {
            message: String::from(
                "zenui-dx12 render pipeline requires DxilGraphics or Aot DXIL bytecode",
            ),
        }),
    }
}

fn extract_compute_dxil(
    source: ShaderSourcePayload<'_>,
) -> Result<(&[u8], Option<[u8; 32]>), GpuError> {
    match source {
        ShaderSourcePayload::Dxil(cs) => Ok((cs, None)),
        ShaderSourcePayload::Aot(aot) => {
            let cs = aot.dxil_cs.ok_or_else(|| GpuError::ShaderBundleInvalid {
                message: format!(
                    "AOT shader `{}` missing Windows DXIL compute bytecode",
                    aot.name
                ),
            })?;
            Ok((cs, aot.dxil_cs_sha256))
        }
        _ => Err(GpuError::ShaderBundleInvalid {
            message: String::from("zenui-dx12 compute pipeline requires Dxil or Aot DXIL bytecode"),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_graphics_pso_name(
    root_sig_hash: &[u8; 32],
    vs_dxil: &[u8],
    vs_precomputed_sha: Option<[u8; 32]>,
    vs_dxbc_digest: &[u8; 16],
    ps_dxil: Option<&[u8]>,
    ps_precomputed_sha: Option<[u8; 32]>,
    ps_dxbc_digest: Option<&[u8; 16]>,
    desc: &RenderPipelineDescriptor<'_>,
) -> String {
    let mut data = Vec::with_capacity(288);
    data.extend_from_slice(root_sig_hash);
    // 离线 AOT 透传预计算 SHA-256，免去运行期对数十 KiB 字节码重算 SHA-256；
    // 同时混入已由 `validate_dxbc_container` 验真的 DXBC 16 字节校验和与字节长度，防止伪造摘要撞名。
    let vs_hash = vs_precomputed_sha.unwrap_or_else(|| compute_sha256(vs_dxil));
    data.extend_from_slice(&vs_hash);
    data.extend_from_slice(vs_dxbc_digest);
    data.extend_from_slice(&(vs_dxil.len() as u64).to_le_bytes());
    if let Some(ps) = ps_dxil {
        data.push(1);
        let ps_hash = ps_precomputed_sha.unwrap_or_else(|| compute_sha256(ps));
        data.extend_from_slice(&ps_hash);
        if let Some(digest) = ps_dxbc_digest {
            data.extend_from_slice(digest);
        }
        data.extend_from_slice(&(ps.len() as u64).to_le_bytes());
    } else {
        data.push(0);
    }
    data.push(desc.topology as u8);
    data.push(desc.color_targets.len() as u8);
    for t in desc.color_targets {
        data.push(t.format as u8);
        data.extend_from_slice(&format!("{:?}{:?}", t.blend, t.write_mask).into_bytes());
    }
    if let Some(ds) = desc.depth_stencil {
        data.push(1);
        data.push(ds.format as u8);
        data.push(u8::from(ds.depth_write_enabled));
        data.push(ds.depth_compare as u8);
    } else {
        data.push(0);
    }
    data.push(desc.vertex_buffers.len() as u8);
    for vb in desc.vertex_buffers {
        data.extend_from_slice(&vb.array_stride.to_le_bytes());
        data.push(vb.step_mode as u8);
        data.push(vb.attributes.len() as u8);
        for a in vb.attributes {
            data.push(a.format as u8);
            data.extend_from_slice(&a.offset.to_le_bytes());
            data.extend_from_slice(&a.shader_location.to_le_bytes());
        }
    }
    format!("gfx_{}", format_sha256_hex(&compute_sha256(&data)))
}

fn compute_compute_pso_name(
    root_sig_hash: &[u8; 32],
    cs_dxil: &[u8],
    cs_precomputed_sha: Option<[u8; 32]>,
    cs_dxbc_digest: &[u8; 16],
) -> String {
    let mut data = Vec::with_capacity(96);
    data.extend_from_slice(root_sig_hash);
    let cs_hash = cs_precomputed_sha.unwrap_or_else(|| compute_sha256(cs_dxil));
    data.extend_from_slice(&cs_hash);
    data.extend_from_slice(cs_dxbc_digest);
    data.extend_from_slice(&(cs_dxil.len() as u64).to_le_bytes());
    format!("cmp_{}", format_sha256_hex(&compute_sha256(&data)))
}

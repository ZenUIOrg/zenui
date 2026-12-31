//! 确定性 D3D12 根签名构造器与缓存，精确对齐 Naga 30.0.2 HLSL SM 6.0 离线 AOT 绑定 ABI。
//!
//! ABI 布局规则：
//! - 任一绑定组含 `BindingSlotKind::Sampler` 时，挂载共享 `space8` (`t0..=t7`) 结构化索引 SRV 表与
//!   2048 槽全局非比较采样器堆表 `s0..=s2047, space0`（刻意不含 `space1` 比较采样器堆）；
//! - 每组 `G` 内的非动态 CBV、2D/3D 纹理 SRV 与 `ReadOnlyStorageBuffer` (`ByteAddressBuffer` RAW SRV)
//!   按 `binding` 升序合并进单个描述符表根参数；
//! - 每组 `G` 内的动态偏移 Uniform 缓冲 (`dynamic_offset: true`) 直接映射为独立 Root CBV，使
//!   `set_bind_slots` 仅需一次 `SetGraphicsRootConstantBufferView`、零每绘制描述符拷贝；
//! - `root_constants_bytes > 0` 时挂载 `space9, b0` 32-bit 根常量参数（与 `@group(0..=7)` 及 `space8` 零冲突）。

use std::collections::HashMap;
use std::ptr;
use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_0, D3D12_DESCRIPTOR_RANGE, D3D12_DESCRIPTOR_RANGE_TYPE_CBV,
    D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
    D3D12_DESCRIPTOR_RANGE_TYPE_UAV, D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR,
    D3D12_ROOT_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER, D3D12_ROOT_PARAMETER_0,
    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER_TYPE_CBV,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_SIGNATURE_DESC,
    D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT, D3D12_ROOT_SIGNATURE_FLAG_NONE,
    D3D12_SHADER_VISIBILITY_ALL, D3D12SerializeRootSignature, ID3D12Device, ID3D12RootSignature,
};
use zenui_gpu::{
    BindingSlotKind, GpuError, HLSL_SAMPLER_INDEX_BUFFER_SPACE, NAGA_SAMPLER_HEAP_CAPACITY,
    ShaderStageFlags, StaticBindSlotEntry, compute_sha256,
};

use crate::adapter::MAX_ROOT_CONSTANTS_BYTES;
use crate::conv::{map_win32_error, to_d3d12_visibility};
use crate::heaps::SPACE8_INDEX_SRV_SLOTS;

/// 最大绑定组数量（`@group(0..=7)`；`space8` 保留给采样器索引表，`space9` 保留给根常量）。
pub(crate) const MAX_BIND_GROUPS: usize = 8;

/// 根常量专用寄存器空间 `space9`。
const ROOT_CONSTANTS_REGISTER_SPACE: u32 = 9;

/// D3D12 根签名硬件预算上限（64 DWORDs）。
const MAX_ROOT_SIGNATURE_DWORDS: u32 = 64;

/// 规范化后的单组静态绑定布局（按 `binding` 升序排列，含动态 UBO 与描述符表槽位映射）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dx12BindSlotLayout {
    pub(crate) entries: Vec<StaticBindSlotEntry>,
    /// 非动态 CBV/SRV 条目在 `BindGroup` 连续描述符表中的顺序（与 `entries` 子集对齐）。
    pub(crate) table_entries: Vec<StaticBindSlotEntry>,
    /// 动态偏移 Uniform 条目按 `binding` 升序排列的列表（决定 `dynamic_offsets` 下标顺序）。
    pub(crate) dynamic_uniform_entries: Vec<StaticBindSlotEntry>,
    /// 该组是否包含至少一个非比较采样器。
    pub(crate) has_sampler: bool,
}

impl Dx12BindSlotLayout {
    pub(crate) fn from_entries(raw_entries: &[StaticBindSlotEntry]) -> Result<Self, GpuError> {
        let mut entries = raw_entries.to_vec();
        entries.sort_by_key(|e| e.binding);
        for pair in entries.windows(2) {
            if pair[0].binding == pair[1].binding {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "duplicate binding {} in StaticBindLayoutDescriptor",
                        pair[0].binding
                    ),
                });
            }
        }
        let mut table_entries = Vec::new();
        let mut dynamic_uniform_entries = Vec::new();
        let mut has_sampler = false;

        for &entry in &entries {
            match entry.kind {
                BindingSlotKind::UniformBuffer {
                    dynamic_offset: true,
                    ..
                } => dynamic_uniform_entries.push(entry),
                BindingSlotKind::UniformBuffer {
                    dynamic_offset: false,
                    ..
                }
                | BindingSlotKind::ReadOnlyStorageBuffer { .. }
                | BindingSlotKind::StorageBuffer { .. }
                | BindingSlotKind::Texture2d { .. }
                | BindingSlotKind::Texture3d { .. } => table_entries.push(entry),
                BindingSlotKind::Sampler => has_sampler = true,
            }
        }

        Ok(Self {
            entries,
            table_entries,
            dynamic_uniform_entries,
            has_sampler,
        })
    }

    pub(crate) fn table_descriptor_count(&self) -> u32 {
        self.table_entries.len() as u32
    }
}

/// 单个绑定组在某份已编译 [`CachedRootSignature`] 中占据的根参数索引。
#[derive(Clone, Debug)]
pub(crate) struct GroupRootBinding {
    /// 非动态 CBV/SRV 描述符表的根参数索引（该组无静态表资源时为 `None`）。
    pub(crate) table_param: Option<u32>,
    /// 该组每个动态偏移 Uniform 对应的 Root CBV 根参数索引（顺序与 `dynamic_uniform_entries` 一致）。
    pub(crate) dynamic_cbv_params: Vec<u32>,
    /// 对应布局的规范化拷贝（用于在 `set_bind_slots` 校验布局兼容性）。
    pub(crate) layout_fingerprint: [u8; 32],
}

/// 已序列化并缓存的 D3D12 根签名与完整参数索引映射。
pub(crate) struct CachedRootSignature {
    pub(crate) raw: ID3D12RootSignature,
    pub(crate) hash: [u8; 32],
    pub(crate) space8_table_param: Option<u32>,
    pub(crate) sampler_heap_param: Option<u32>,
    pub(crate) root_constants_param: Option<u32>,
    pub(crate) root_constants_bytes: u32,
    pub(crate) groups: Vec<GroupRootBinding>,
}

/// 单个绑定组布局的确定性 SHA-256 指纹（用于管线与绑定组兼容校验及根签名缓存键）。
pub(crate) fn layout_fingerprint(layout: &Dx12BindSlotLayout) -> [u8; 32] {
    let mut buf = Vec::with_capacity(layout.entries.len() * 16 + 4);
    buf.extend_from_slice(&(layout.entries.len() as u32).to_le_bytes());
    for entry in &layout.entries {
        buf.extend_from_slice(&entry.binding.to_le_bytes());
        let vis_bits = (u8::from(entry.visibility.contains(ShaderStageFlags::VERTEX)))
            | (u8::from(entry.visibility.contains(ShaderStageFlags::FRAGMENT)) << 1)
            | (u8::from(entry.visibility.contains(ShaderStageFlags::COMPUTE)) << 2);
        buf.push(vis_bits);
        match entry.kind {
            BindingSlotKind::UniformBuffer {
                dynamic_offset,
                min_size,
            } => {
                buf.push(1);
                buf.push(u8::from(dynamic_offset));
                buf.extend_from_slice(&min_size.to_le_bytes());
            }
            BindingSlotKind::ReadOnlyStorageBuffer { min_size } => {
                buf.push(2);
                buf.extend_from_slice(&min_size.to_le_bytes());
            }
            BindingSlotKind::StorageBuffer { min_size } => {
                buf.push(6);
                buf.extend_from_slice(&min_size.to_le_bytes());
            }
            BindingSlotKind::Texture2d { filterable } => {
                buf.push(3);
                buf.push(u8::from(filterable));
            }
            BindingSlotKind::Texture3d { filterable } => {
                buf.push(4);
                buf.push(u8::from(filterable));
            }
            BindingSlotKind::Sampler => {
                buf.push(5);
            }
        }
    }
    compute_sha256(&buf)
}

/// 根签名按确定性 SHA-256 键值缓存，使共享同一绑定签名的多条管线复用同一 `ID3D12RootSignature`。
#[derive(Default)]
pub(crate) struct RootSignatureCache {
    by_hash: HashMap<[u8; 32], Arc<CachedRootSignature>>,
}

impl RootSignatureCache {
    pub(crate) fn get_or_create(
        &mut self,
        device: &ID3D12Device,
        layouts: &[&Dx12BindSlotLayout],
        root_constants_bytes: u32,
        allow_input_assembler: bool,
    ) -> Result<Arc<CachedRootSignature>, GpuError> {
        if layouts.len() > MAX_BIND_GROUPS {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "bind_slot_layouts count {} exceeds max {MAX_BIND_GROUPS} (space8 reserved for sampler index buffer)",
                    layouts.len()
                ),
            });
        }
        if !root_constants_bytes.is_multiple_of(4)
            || root_constants_bytes > MAX_ROOT_CONSTANTS_BYTES
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "root_constants_bytes {root_constants_bytes} must be 4-byte aligned and <= {MAX_ROOT_CONSTANTS_BYTES}"
                ),
            });
        }

        let mut hash_input = Vec::with_capacity(layouts.len() * 32 + 8);
        hash_input.push(u8::from(allow_input_assembler));
        hash_input.extend_from_slice(&root_constants_bytes.to_le_bytes());
        hash_input.extend_from_slice(&(layouts.len() as u32).to_le_bytes());
        let mut group_fps = Vec::with_capacity(layouts.len());
        for layout in layouts {
            let fp = layout_fingerprint(layout);
            hash_input.extend_from_slice(&fp);
            group_fps.push(fp);
        }
        let hash = compute_sha256(&hash_input);
        if let Some(existing) = self.by_hash.get(&hash) {
            return Ok(Arc::clone(existing));
        }

        let any_sampler = layouts.iter().any(|l| l.has_sampler);
        let mut range_storage: Vec<Vec<D3D12_DESCRIPTOR_RANGE>> = Vec::new();
        let mut params: Vec<D3D12_ROOT_PARAMETER> = Vec::new();
        let mut dword_cost: u32 = 0;

        // 1. 若任一绑定组含采样器，挂载共享 `space8` (`t0..=t7`) 索引表与 `nagaSamplerHeap[2048]` (`s0..=s2047, space0`)。
        let (space8_table_param, sampler_heap_param) = if any_sampler {
            let space8_ranges = vec![D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: SPACE8_INDEX_SRV_SLOTS,
                BaseShaderRegister: 0,
                RegisterSpace: u32::from(HLSL_SAMPLER_INDEX_BUFFER_SPACE),
                OffsetInDescriptorsFromTableStart: 0,
            }];
            let space8_idx = range_storage.len();
            range_storage.push(space8_ranges);
            let space8_param_idx = params.len() as u32;
            params.push(D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: 1,
                        pDescriptorRanges: ptr::null(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            });
            // 暂将 range_storage 下标编码后在最终定址前一次性回填稳定指针。
            let _ = space8_idx;

            let sampler_ranges = vec![D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER,
                NumDescriptors: NAGA_SAMPLER_HEAP_CAPACITY,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 0,
            }];
            range_storage.push(sampler_ranges);
            let sampler_param_idx = params.len() as u32;
            params.push(D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: 1,
                        pDescriptorRanges: ptr::null(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            });
            dword_cost += 2;
            (Some(space8_param_idx), Some(sampler_param_idx))
        } else {
            (None, None)
        };

        // 2. 逐组添加描述符表（静态 CBV / 纹理 SRV / ReadOnlyStorageBuffer RAW SRV）与动态 Root CBV。
        let mut groups = Vec::with_capacity(layouts.len());
        let mut table_param_to_storage_idx: Vec<(usize, usize)> = Vec::new();
        if any_sampler {
            table_param_to_storage_idx.push((0, 0));
            table_param_to_storage_idx.push((1, 1));
        }

        for (g, layout) in layouts.iter().enumerate() {
            let group_space = g as u32;
            let table_param = if !layout.table_entries.is_empty() {
                let mut combined_vis = ShaderStageFlags::default();
                let mut ranges = Vec::with_capacity(layout.table_entries.len());
                for (slot_idx, entry) in layout.table_entries.iter().enumerate() {
                    combined_vis |= entry.visibility;
                    let range_type = match entry.kind {
                        BindingSlotKind::UniformBuffer { .. } => D3D12_DESCRIPTOR_RANGE_TYPE_CBV,
                        BindingSlotKind::ReadOnlyStorageBuffer { .. }
                        | BindingSlotKind::Texture2d { .. }
                        | BindingSlotKind::Texture3d { .. } => D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                        BindingSlotKind::StorageBuffer { .. } => D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                        BindingSlotKind::Sampler => {
                            unreachable!("samplers excluded from table_entries")
                        }
                    };
                    ranges.push(D3D12_DESCRIPTOR_RANGE {
                        RangeType: range_type,
                        NumDescriptors: 1,
                        BaseShaderRegister: entry.binding,
                        RegisterSpace: group_space,
                        OffsetInDescriptorsFromTableStart: slot_idx as u32,
                    });
                }
                let storage_idx = range_storage.len();
                let num_ranges = ranges.len() as u32;
                range_storage.push(ranges);
                let param_idx = params.len();
                params.push(D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                            NumDescriptorRanges: num_ranges,
                            pDescriptorRanges: ptr::null(),
                        },
                    },
                    ShaderVisibility: to_d3d12_visibility(combined_vis),
                });
                table_param_to_storage_idx.push((param_idx, storage_idx));
                dword_cost += 1;
                Some(param_idx as u32)
            } else {
                None
            };

            let mut dynamic_cbv_params = Vec::with_capacity(layout.dynamic_uniform_entries.len());
            for entry in &layout.dynamic_uniform_entries {
                let param_idx = params.len() as u32;
                params.push(D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        Descriptor: D3D12_ROOT_DESCRIPTOR {
                            ShaderRegister: entry.binding,
                            RegisterSpace: group_space,
                        },
                    },
                    ShaderVisibility: to_d3d12_visibility(entry.visibility),
                });
                dynamic_cbv_params.push(param_idx);
                dword_cost += 2;
            }

            groups.push(GroupRootBinding {
                table_param,
                dynamic_cbv_params,
                layout_fingerprint: group_fps[g],
            });
        }

        // 3. 可选 32-bit 根常量（置于 `space9, b0`，避免与任何 WGSL group 或 `space8` 冲突）。
        let root_constants_param = if root_constants_bytes > 0 {
            let num_values = root_constants_bytes / 4;
            let param_idx = params.len() as u32;
            params.push(D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: ROOT_CONSTANTS_REGISTER_SPACE,
                        Num32BitValues: num_values,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            });
            dword_cost += num_values;
            Some(param_idx)
        } else {
            None
        };

        if dword_cost > MAX_ROOT_SIGNATURE_DWORDS {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "D3D12 root signature cost {dword_cost} DWORDs exceeds limit {MAX_ROOT_SIGNATURE_DWORDS}"
                ),
            });
        }

        // `range_storage` 不再扩容，此时回填所有 `pDescriptorRanges` 指针以保证稳定指向。
        for (param_idx, storage_idx) in table_param_to_storage_idx {
            let ranges = &range_storage[storage_idx];
            params[param_idx].Anonymous.DescriptorTable = D3D12_ROOT_DESCRIPTOR_TABLE {
                NumDescriptorRanges: ranges.len() as u32,
                pDescriptorRanges: ranges.as_ptr(),
            };
        }

        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: if params.is_empty() {
                ptr::null()
            } else {
                params.as_ptr()
            },
            NumStaticSamplers: 0,
            pStaticSamplers: ptr::null(),
            Flags: if allow_input_assembler {
                D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT
            } else {
                D3D12_ROOT_SIGNATURE_FLAG_NONE
            },
        };

        // SAFETY: `params` 与 `range_storage` 在 `D3D12SerializeRootSignature` 期间全部存活且不可变；
        // 序列化后的字节切片传给 `CreateRootSignature` 并立即释放临时 COM blob。
        let raw: ID3D12RootSignature = unsafe {
            let mut blob = None;
            let mut err_blob = None;
            let hr = D3D12SerializeRootSignature(
                &desc,
                D3D_ROOT_SIGNATURE_VERSION_1_0,
                &mut blob,
                Some(&mut err_blob),
            );
            if let Err(err) = hr {
                let detail = err_blob
                    .map(|b| {
                        let p = b.GetBufferPointer().cast::<u8>();
                        let len = b.GetBufferSize();
                        if p.is_null() || len == 0 {
                            String::new()
                        } else {
                            String::from_utf8_lossy(std::slice::from_raw_parts(p, len)).into_owned()
                        }
                    })
                    .unwrap_or_default();
                return Err(GpuError::Validation {
                    message: format!("D3D12SerializeRootSignature failed: {err}: {detail}"),
                });
            }
            let blob = blob.ok_or_else(|| GpuError::Validation {
                message: String::from("D3D12SerializeRootSignature returned null blob"),
            })?;
            let p = blob.GetBufferPointer().cast::<u8>();
            let len = blob.GetBufferSize();
            if p.is_null() || len == 0 {
                return Err(GpuError::Validation {
                    message: String::from("D3D12SerializeRootSignature returned empty blob"),
                });
            }
            let bytes = std::slice::from_raw_parts(p, len);
            device
                .CreateRootSignature(0, bytes)
                .map_err(|e| map_win32_error("CreateRootSignature", e))?
        };

        let cached = Arc::new(CachedRootSignature {
            raw,
            hash,
            space8_table_param,
            sampler_heap_param,
            root_constants_param,
            root_constants_bytes,
            groups,
        });
        self.by_hash.insert(hash, Arc::clone(&cached));
        Ok(cached)
    }

    pub(crate) fn clear(&mut self) {
        self.by_hash.clear();
    }
}

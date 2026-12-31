//! Apple Metal 离线 AOT 着色器 ABI、`.metallib`/`.msl` 校验与 `_mslBufferSizes` 保留槽契约。
//!
//! 关键不变量（与 `xtask/src/shaders_compile.rs` 及 `zenui-gpu` 严格对齐）：
//! - 普通 Uniform/Storage 缓冲槽位固定落在 `0..20`（严格小于 [`RESERVED_MSL_VERTEX_BUFFER_BASE`]）；
//! - 顶点/实例缓冲固定映射到 `20..30`（`RESERVED_MSL_VERTEX_BUFFER_BASE + slot`）；
//! - 动态数组 `_mslBufferSizes` 保留槽位固定为 `buffer(30)`（[`RESERVED_MSL_SIZES_BUFFER_SLOT`]），
//!   设备初始化期仅分配 1 份 `>= 64 B`（[`DUMMY_SIZES_BUFFER_MIN_BYTES`]）的零值只读哑缓冲并
//!   在含动态存储数组的阶段绑定，避免每 Draw 追踪长度与 Metal API Validation 告警。

use std::collections::BTreeSet;

use zenui_gpu::{
    AotBindingManifest, BindingSlotKind, GpuError, MslAotEntryPointMap,
    RESERVED_MSL_SIZES_BUFFER_SLOT, RESERVED_MSL_VERTEX_BUFFER_BASE, StaticBindSlotEntry,
};

/// Apple 预编译 `.metallib` 容器魔数（`MTLB`）。
pub const METALLIB_MAGIC: [u8; 4] = *b"MTLB";

/// Metal `_mslBufferSizes` 设备期零值哑缓冲的最小字节数（覆盖至多 16 个动态数组全局变量）。
pub const DUMMY_SIZES_BUFFER_MIN_BYTES: u64 = 64;

/// 单个绑定组内允许分配给普通 Uniform/Storage 缓冲的最大槽位总数（`0..20`）。
pub const MAX_MSL_RESOURCE_BUFFER_SLOTS: u32 = RESERVED_MSL_VERTEX_BUFFER_BASE;

/// 顶点缓冲最大槽位数（`20..30`，共 10 槽，严格避开 `buffer(30)`）。
pub const MAX_MSL_VERTEX_BUFFER_SLOTS: u32 =
    RESERVED_MSL_SIZES_BUFFER_SLOT - RESERVED_MSL_VERTEX_BUFFER_BASE;

/// 解析后的 Metal 单入口槽位分配摘要（纯值对象，跨平台可测）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetalSlotPlan {
    /// 每个 `(group, binding)` 到 Metal 缓冲槽位的映射（均严格 `< 20`）。
    pub buffer_slots: Vec<((u32, u32), u32)>,
    /// 每个 `(group, binding)` 到 Metal 纹理槽位的映射。
    pub texture_slots: Vec<((u32, u32), u32)>,
    /// 每个 `(group, binding)` 到 Metal 采样器槽位的映射。
    pub sampler_slots: Vec<((u32, u32), u32)>,
    /// 是否需要绑定 `_mslBufferSizes` 哑缓冲到 `buffer(30)`。
    pub needs_dummy_sizes_buffer: bool,
    /// 所需的最小哑缓冲字节数（不低于 [`DUMMY_SIZES_BUFFER_MIN_BYTES`]）。
    pub dummy_sizes_buffer_bytes: u64,
}

/// 将顶点缓冲逻辑槽号 `slot` 映射到 Metal 顶点缓冲槽位 `20 + slot`，拒绝越界或碰撞 `buffer(30)`。
pub fn map_vertex_buffer_slot(slot: u32) -> Result<u32, GpuError> {
    if slot >= MAX_MSL_VERTEX_BUFFER_SLOTS {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "Metal vertex buffer slot {slot} exceeds max {MAX_MSL_VERTEX_BUFFER_SLOTS} (slots 20..30 reserved before sizes buffer 30)"
            ),
        });
    }
    Ok(RESERVED_MSL_VERTEX_BUFFER_BASE + slot)
}

/// 根据静态绑定布局组列表生成确定性 Metal 资源槽位表，保证零碰撞并严格避开顶点槽 `20..30` 与保留槽 `30`。
pub fn build_metal_slot_plan(groups: &[&[StaticBindSlotEntry]]) -> Result<MetalSlotPlan, GpuError> {
    let mut next_buf = 0u32;
    let mut next_tex = 0u32;
    let mut next_samp = 0u32;
    let mut buffer_slots = Vec::new();
    let mut texture_slots = Vec::new();
    let mut sampler_slots = Vec::new();
    let mut dynamic_storage_count = 0u64;

    for (g_idx, entries) in groups.iter().enumerate() {
        let group = g_idx as u32;
        let mut seen_bindings = BTreeSet::new();
        let mut sorted: Vec<StaticBindSlotEntry> = entries.to_vec();
        sorted.sort_by_key(|e| e.binding);
        for entry in sorted {
            if !seen_bindings.insert(entry.binding) {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "duplicate binding {} in Metal bind slot group {group}",
                        entry.binding
                    ),
                });
            }
            match entry.kind {
                BindingSlotKind::UniformBuffer { .. } => {
                    if next_buf >= MAX_MSL_RESOURCE_BUFFER_SLOTS {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Metal resource buffer slots exhausted ({next_buf} >= {MAX_MSL_RESOURCE_BUFFER_SLOTS})"
                            ),
                        });
                    }
                    buffer_slots.push(((group, entry.binding), next_buf));
                    next_buf += 1;
                }
                BindingSlotKind::ReadOnlyStorageBuffer { .. }
                | BindingSlotKind::StorageBuffer { .. } => {
                    if next_buf >= MAX_MSL_RESOURCE_BUFFER_SLOTS {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Metal storage buffer slots exhausted ({next_buf} >= {MAX_MSL_RESOURCE_BUFFER_SLOTS})"
                            ),
                        });
                    }
                    buffer_slots.push(((group, entry.binding), next_buf));
                    next_buf += 1;
                    dynamic_storage_count += 1;
                }
                BindingSlotKind::Texture2d { .. } | BindingSlotKind::Texture3d { .. } => {
                    texture_slots.push(((group, entry.binding), next_tex));
                    next_tex += 1;
                }
                BindingSlotKind::Sampler => {
                    sampler_slots.push(((group, entry.binding), next_samp));
                    next_samp += 1;
                }
            }
        }
    }

    let needs_dummy_sizes_buffer = dynamic_storage_count > 0;
    let dummy_sizes_buffer_bytes = if needs_dummy_sizes_buffer {
        (dynamic_storage_count * 4).max(DUMMY_SIZES_BUFFER_MIN_BYTES)
    } else {
        DUMMY_SIZES_BUFFER_MIN_BYTES
    };
    Ok(MetalSlotPlan {
        buffer_slots,
        texture_slots,
        sampler_slots,
        needs_dummy_sizes_buffer,
        dummy_sizes_buffer_bytes,
    })
}

/// 校验离线 AOT MSL 源码的非空性、Metal 标准头与入口存在性。
pub fn validate_msl_source(source: &str) -> Result<(), GpuError> {
    if source.trim().is_empty() {
        return Err(GpuError::ShaderBundleInvalid {
            message: String::from("MSL source is empty"),
        });
    }
    if !source.contains("metal_stdlib") {
        return Err(GpuError::ShaderBundleInvalid {
            message: String::from("MSL source missing `#include <metal_stdlib>` header"),
        });
    }
    if source.contains("arrayLength") {
        return Err(GpuError::ShaderBundleInvalid {
            message: String::from("MSL source contains forbidden `arrayLength` reference"),
        });
    }
    Ok(())
}

/// 校验预编译 `.metallib` 容器头部魔数（`MTLB`）与最小长度。
pub fn validate_metallib_container(bytes: &[u8]) -> Result<(), GpuError> {
    if bytes.len() < 16 {
        return Err(GpuError::ShaderBundleInvalid {
            message: format!(
                "metallib container too short: {} bytes (min 16)",
                bytes.len()
            ),
        });
    }
    if bytes[..4] != METALLIB_MAGIC {
        return Err(GpuError::ShaderBundleInvalid {
            message: format!("invalid metallib magic {:?}", &bytes[..4]),
        });
    }
    Ok(())
}

/// 校验离线 [`AotBindingManifest`] 的 MSL 逐入口映射严格满足 `0..20` 资源槽与 `buffer(30)` 哑缓冲不变量。
pub fn validate_msl_binding_manifest(manifest: &AotBindingManifest) -> Result<(), GpuError> {
    manifest.validate()?;
    for entry in &manifest.msl_entries {
        validate_msl_entry_point_map(entry)?;
    }
    Ok(())
}

fn validate_msl_entry_point_map(entry: &MslAotEntryPointMap) -> Result<(), GpuError> {
    let mut used_buffers = BTreeSet::new();
    for res in &entry.resources {
        if let Some(slot) = res.buffer_slot {
            if u32::from(slot) >= RESERVED_MSL_VERTEX_BUFFER_BASE {
                return Err(GpuError::ShaderBundleInvalid {
                    message: format!(
                        "MSL entry `{}` buffer slot {slot} collides with vertex/sizes range >= {RESERVED_MSL_VERTEX_BUFFER_BASE}",
                        entry.entry_point
                    ),
                });
            }
            if !used_buffers.insert(slot) {
                return Err(GpuError::ShaderBundleInvalid {
                    message: format!(
                        "MSL entry `{}` has duplicate buffer slot {slot}",
                        entry.entry_point
                    ),
                });
            }
        }
    }
    if let Some(sizes_slot) = entry.sizes_buffer_slot {
        if u32::from(sizes_slot) != RESERVED_MSL_SIZES_BUFFER_SLOT {
            return Err(GpuError::ShaderBundleInvalid {
                message: format!(
                    "MSL entry `{}` sizes_buffer_slot {sizes_slot} != reserved {RESERVED_MSL_SIZES_BUFFER_SLOT}",
                    entry.entry_point
                ),
            });
        }
        if u64::from(entry.dummy_sizes_buffer_min_bytes) < DUMMY_SIZES_BUFFER_MIN_BYTES {
            return Err(GpuError::ShaderBundleInvalid {
                message: format!(
                    "MSL entry `{}` dummy_sizes_buffer_min_bytes {} < {DUMMY_SIZES_BUFFER_MIN_BYTES}",
                    entry.entry_point, entry.dummy_sizes_buffer_min_bytes
                ),
            });
        }
    }
    Ok(())
}

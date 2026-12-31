//! SPIR-V 1.3 离线字节码校验器与 `VkPipelineCache` 磁盘持久化头格式。
//!
//! 关键不变量：
//! - 离线 `.spv` 严格校验 4 字节对齐、小端魔数 `0x0723_0203`、版本 `1.0..=1.6` 与非空指令流；
//! - `VkPipelineCache` 文件头绑定完整 [`PsoCacheKey`] + 16 字节 `pipelineCacheUUID` + 负载 SHA-256，
//!   驱动/硬件/着色器包任一失配自动判定失效并安全重建；Lavapipe 等软件回退适配器绕过落盘。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use zenui_gpu::{AotBindingManifest, GpuError, PsoCacheKey, PsoCachePolicy, compute_sha256};

static NEXT_VK_CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// SPIR-V 二进制流小端魔数。
pub const SPIRV_MAGIC: u32 = 0x0723_0203;

/// `zenui-vulkan` 磁盘 `VkPipelineCache` 封装文件魔数。
pub const VULKAN_CACHE_MAGIC: [u8; 4] = *b"ZVPC";

/// `zenui-vulkan` 磁盘缓存头结构版本。
pub const VULKAN_CACHE_SCHEMA_VERSION: u32 = 1;

/// 封装文件固定头字节数：`magic(4) + schema(4) + uuid(16) + key_sha(32) + len(8) + sha(32) = 96 B`。
pub const VULKAN_CACHE_HEADER_BYTES: usize = 96;

/// 解析后的 SPIR-V 头部元数据。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpirvHeader {
    /// 主版本号（如 `1`）。
    pub major: u8,
    /// 次版本号（如 `3` 对应 SPIR-V 1.3）。
    pub minor: u8,
    /// ID 上界。
    pub id_bound: u32,
    /// 32-bit 字总数。
    pub word_count: usize,
}

/// 校验小端 SPIR-V 字节流并解析为对齐的 `Vec<u32>` 字流。
pub fn decode_spirv_words(bytes: &[u8]) -> Result<(SpirvHeader, Vec<u32>), GpuError> {
    if bytes.len() < 20 || !bytes.len().is_multiple_of(4) {
        return Err(GpuError::ShaderBundleInvalid {
            message: format!(
                "SPIR-V byte length {} must be >= 20 and 4-byte aligned",
                bytes.len()
            ),
        });
    }
    let mut words = Vec::with_capacity(bytes.len() / 4);
    for &chunk in bytes.as_chunks::<4>().0 {
        words.push(u32::from_le_bytes(chunk));
    }
    let header = validate_spirv_words(&words)?;
    Ok((header, words))
}

/// 校验 SPIR-V 字节流并返回头部信息（不返回拷贝字流）。
pub fn validate_spirv_bytes(bytes: &[u8]) -> Result<SpirvHeader, GpuError> {
    decode_spirv_words(bytes).map(|(h, _)| h)
}

/// 校验已对齐的 SPIR-V 32-bit 字流头部与基本结构完整性。
pub fn validate_spirv_words(words: &[u32]) -> Result<SpirvHeader, GpuError> {
    if words.len() < 6 {
        return Err(GpuError::ShaderBundleInvalid {
            message: format!("SPIR-V stream too short: {} words", words.len()),
        });
    }
    if words[0] != SPIRV_MAGIC {
        return Err(GpuError::ShaderBundleInvalid {
            message: format!("invalid SPIR-V magic 0x{:08x}", words[0]),
        });
    }
    let major = ((words[1] >> 16) & 0xFF) as u8;
    let minor = ((words[1] >> 8) & 0xFF) as u8;
    if major != 1 || minor > 6 {
        return Err(GpuError::ShaderBundleInvalid {
            message: format!("unsupported SPIR-V version {major}.{minor}"),
        });
    }
    let id_bound = words[3];
    if id_bound == 0 {
        return Err(GpuError::ShaderBundleInvalid {
            message: String::from("SPIR-V id_bound must be > 0"),
        });
    }
    if words[4] != 0 {
        return Err(GpuError::ShaderBundleInvalid {
            message: format!("SPIR-V reserved schema word must be 0, got {}", words[4]),
        });
    }
    Ok(SpirvHeader {
        major,
        minor,
        id_bound,
        word_count: words.len(),
    })
}

/// 校验离线 [`AotBindingManifest`] 的 SPIR-V 恒等绑定映射无重复且组号在 Vulkan 兼容上限内。
pub fn validate_spirv_binding_manifest(manifest: &AotBindingManifest) -> Result<(), GpuError> {
    manifest.validate()?;
    let mut seen = BTreeSet::new();
    for b in &manifest.spirv.bindings {
        if b.group >= 8 {
            return Err(GpuError::ShaderBundleInvalid {
                message: format!("SPIR-V descriptor set {} exceeds ZenUI max 8", b.group),
            });
        }
        if !seen.insert((b.group, b.binding)) {
            return Err(GpuError::ShaderBundleInvalid {
                message: format!("duplicate SPIR-V binding ({}, {})", b.group, b.binding),
            });
        }
    }
    Ok(())
}

/// `VkPipelineCache` 封装文件解码后的头部摘要。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VulkanPipelineCacheHeader {
    /// 文件格式版本号。
    pub schema_version: u32,
    /// Vulkan 物理设备 `pipelineCacheUUID`。
    pub pipeline_cache_uuid: [u8; 16],
    /// `PsoCacheKey` 规范 SHA-256 指纹。
    pub key_sha256: [u8; 32],
    /// 负载字节长度。
    pub payload_len: u64,
    /// 负载体 SHA-256 摘要。
    pub payload_sha256: [u8; 32],
}

/// `VkPipelineCache` 磁盘解码失败原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VulkanCacheDecodeError {
    /// 文件短于 96 字节头部。
    TruncatedHeader,
    /// 魔数错误。
    InvalidMagic,
    /// 架构版本不匹配。
    SchemaMismatch {
        /// 文件内版本号。
        found: u32,
    },
    /// 物理设备 `pipelineCacheUUID` 不匹配。
    UuidMismatch,
    /// `PsoCacheKey` 不匹配。
    KeyMismatch,
    /// 负载长度不匹配。
    LengthMismatch,
    /// 负载 SHA-256 校验失败。
    ChecksumMismatch,
}

/// 计算 `VkPipelineCache` 键指纹（绑定设备/驱动/着色器包 SHA-256）。
#[must_use]
pub fn compute_vk_cache_key_sha256(key: &PsoCacheKey) -> [u8; 32] {
    let mut buf = Vec::with_capacity(144);
    buf.extend_from_slice(&key.adapter_luid.to_le_bytes());
    buf.extend_from_slice(&key.vendor_id.to_le_bytes());
    buf.extend_from_slice(&key.device_id.to_le_bytes());
    buf.extend_from_slice(&key.subsys_id.to_le_bytes());
    buf.extend_from_slice(&key.revision.to_le_bytes());
    buf.extend_from_slice(&key.driver_version.to_le_bytes());
    buf.extend_from_slice(&key.shader_bundle_sha256);
    buf.extend_from_slice(&key.root_sig_hash);
    buf.extend_from_slice(&key.pso_desc_hash);
    buf.extend_from_slice(&key.schema_version.to_le_bytes());
    compute_sha256(&buf)
}

/// 判定给定策略与回退（如 Lavapipe）标志下是否启用磁盘 `VkPipelineCache`。
#[must_use]
pub const fn should_use_disk_pipeline_cache(
    policy: PsoCachePolicy,
    is_software_fallback: bool,
) -> bool {
    !(policy.bypass_on_fallback && is_software_fallback)
}

/// 封装 `VkPipelineCache` 二进制数据为带 UUID + SHA-256 的落盘字节流。
#[must_use]
pub fn encode_vk_cache_file(
    pipeline_cache_uuid: [u8; 16],
    key: &PsoCacheKey,
    payload: &[u8],
) -> Vec<u8> {
    let key_sha = compute_vk_cache_key_sha256(key);
    let payload_sha = compute_sha256(payload);
    let mut out = Vec::with_capacity(VULKAN_CACHE_HEADER_BYTES + payload.len());
    out.extend_from_slice(&VULKAN_CACHE_MAGIC);
    out.extend_from_slice(&VULKAN_CACHE_SCHEMA_VERSION.to_le_bytes());
    out.extend_from_slice(&pipeline_cache_uuid);
    out.extend_from_slice(&key_sha);
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(&payload_sha);
    out.extend_from_slice(payload);
    out
}

/// 解码并校验磁盘 `VkPipelineCache` 封装字节流。
pub fn decode_vk_cache_file<'a>(
    bytes: &'a [u8],
    expected_uuid: [u8; 16],
    expected_key: &PsoCacheKey,
) -> Result<(VulkanPipelineCacheHeader, &'a [u8]), VulkanCacheDecodeError> {
    if bytes.len() < VULKAN_CACHE_HEADER_BYTES {
        return Err(VulkanCacheDecodeError::TruncatedHeader);
    }
    if bytes[..4] != VULKAN_CACHE_MAGIC {
        return Err(VulkanCacheDecodeError::InvalidMagic);
    }
    let schema_version = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
    if schema_version != VULKAN_CACHE_SCHEMA_VERSION {
        return Err(VulkanCacheDecodeError::SchemaMismatch {
            found: schema_version,
        });
    }
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&bytes[8..24]);
    if uuid != expected_uuid {
        return Err(VulkanCacheDecodeError::UuidMismatch);
    }
    let mut key_sha256 = [0u8; 32];
    key_sha256.copy_from_slice(&bytes[24..56]);
    if key_sha256 != compute_vk_cache_key_sha256(expected_key) {
        return Err(VulkanCacheDecodeError::KeyMismatch);
    }
    let payload_len = u64::from_le_bytes(bytes[56..64].try_into().expect("8 bytes"));
    let mut payload_sha256 = [0u8; 32];
    payload_sha256.copy_from_slice(&bytes[64..96]);
    let payload = &bytes[VULKAN_CACHE_HEADER_BYTES..];
    if payload.len() as u64 != payload_len {
        return Err(VulkanCacheDecodeError::LengthMismatch);
    }
    if compute_sha256(payload) != payload_sha256 {
        return Err(VulkanCacheDecodeError::ChecksumMismatch);
    }
    Ok((
        VulkanPipelineCacheHeader {
            schema_version,
            pipeline_cache_uuid: uuid,
            key_sha256,
            payload_len,
            payload_sha256,
        },
        payload,
    ))
}

/// 经临时文件与原子重命名持久化 `VkPipelineCache`。
pub fn persist_vk_cache_atomic(
    path: &Path,
    pipeline_cache_uuid: [u8; 16],
    key: &PsoCacheKey,
    payload: &[u8],
) -> Result<(), GpuError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| GpuError::Validation {
            message: format!("create Vulkan cache dir {}: {e}", parent.display()),
        })?;
    }
    let encoded = encode_vk_cache_file(pipeline_cache_uuid, key, payload);
    let seq = NEXT_VK_CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("zvpc.tmp.{}.{seq}", std::process::id()));
    fs::write(&tmp, &encoded).map_err(|e| GpuError::Validation {
        message: format!("write Vulkan cache temp {}: {e}", tmp.display()),
    })?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(GpuError::Validation {
            message: format!("rename Vulkan cache {}: {err}", path.display()),
        });
    }
    Ok(())
}

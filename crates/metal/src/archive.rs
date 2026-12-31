//! `MTLBinaryArchive` 磁盘管线缓存头格式、SHA-256 完整性校验与原子落盘策略。
//!
//! 与 `zenui-dx12::pso_cache` 同构：
//! - 缓存文件头绑定完整 [`PsoCacheKey`]（含设备 registryID、着色器总包 SHA-256 与架构版本）及负载 SHA-256；
//! - 任一硬件、驱动、macOS SDK 或着色器包变更自动判定失配并清空重建；
//! - 原子临时文件写入后重命名落盘，杜绝并发或断电产生半截缓存文件；
//! - 软件/虚拟回退适配器按 [`PsoCachePolicy`] 自动绕过落盘。

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use zenui_gpu::{GpuError, PsoCacheKey, PsoCachePolicy, compute_sha256};

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// `zenui-metal` 磁盘 `MTLBinaryArchive` 封装文件魔数。
pub const METAL_ARCHIVE_MAGIC: [u8; 4] = *b"ZMBA";

/// `zenui-metal` 磁盘缓存头结构版本。
pub const METAL_ARCHIVE_SCHEMA_VERSION: u32 = 1;

/// 封装文件固定头部字节数：`magic(4) + schema(4) + key_sha(32) + payload_len(8) + payload_sha(32) = 80 B`。
pub const METAL_ARCHIVE_HEADER_BYTES: usize = 80;

/// 磁盘 `MTLBinaryArchive` 文件解码后的头部摘要。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetalArchiveHeader {
    /// 文件格式版本号。
    pub schema_version: u32,
    /// `PsoCacheKey` 规范序列化的 SHA-256 指纹。
    pub key_sha256: [u8; 32],
    /// 负载字节长度。
    pub payload_len: u64,
    /// 负载体 SHA-256 摘要。
    pub payload_sha256: [u8; 32],
}

/// 磁盘缓存解码失败原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetalArchiveDecodeError {
    /// 文件过短，不足 80 字节头。
    TruncatedHeader,
    /// 魔数不匹配。
    InvalidMagic,
    /// 架构版本不匹配。
    SchemaMismatch {
        /// 文件内版本。
        found: u32,
    },
    /// 缓存键不匹配（硬件/驱动/着色器包已升级）。
    KeyMismatch,
    /// 负载长度与声明不符。
    LengthMismatch,
    /// 负载体 SHA-256 校验失败（文件损坏）。
    ChecksumMismatch,
}

/// 将 [`PsoCacheKey`] 规范化为确定性 32 字节 SHA-256 指纹。
#[must_use]
pub fn compute_archive_key_sha256(key: &PsoCacheKey) -> [u8; 32] {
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

/// 判定给定策略与适配器回退标志下是否应启用磁盘 `MTLBinaryArchive`。
#[must_use]
pub const fn should_use_disk_archive(policy: PsoCachePolicy, is_fallback_adapter: bool) -> bool {
    !(policy.bypass_on_fallback && is_fallback_adapter)
}

/// 打包 `MTLBinaryArchive` 原始字节流为带头部与 SHA-256 校验的落盘缓冲。
#[must_use]
pub fn encode_archive_file(key: &PsoCacheKey, payload: &[u8]) -> Vec<u8> {
    let key_sha = compute_archive_key_sha256(key);
    let payload_sha = compute_sha256(payload);
    let mut out = Vec::with_capacity(METAL_ARCHIVE_HEADER_BYTES + payload.len());
    out.extend_from_slice(&METAL_ARCHIVE_MAGIC);
    out.extend_from_slice(&METAL_ARCHIVE_SCHEMA_VERSION.to_le_bytes());
    out.extend_from_slice(&key_sha);
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(&payload_sha);
    out.extend_from_slice(payload);
    out
}

/// 解码并严格校验磁盘 `MTLBinaryArchive` 封装字节流，返回 `(header, payload)`。
pub fn decode_archive_file<'a>(
    bytes: &'a [u8],
    expected_key: &PsoCacheKey,
) -> Result<(MetalArchiveHeader, &'a [u8]), MetalArchiveDecodeError> {
    if bytes.len() < METAL_ARCHIVE_HEADER_BYTES {
        return Err(MetalArchiveDecodeError::TruncatedHeader);
    }
    if bytes[..4] != METAL_ARCHIVE_MAGIC {
        return Err(MetalArchiveDecodeError::InvalidMagic);
    }
    let schema_version = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
    if schema_version != METAL_ARCHIVE_SCHEMA_VERSION {
        return Err(MetalArchiveDecodeError::SchemaMismatch {
            found: schema_version,
        });
    }
    let mut key_sha256 = [0u8; 32];
    key_sha256.copy_from_slice(&bytes[8..40]);
    if key_sha256 != compute_archive_key_sha256(expected_key) {
        return Err(MetalArchiveDecodeError::KeyMismatch);
    }
    let payload_len = u64::from_le_bytes(bytes[40..48].try_into().expect("8 bytes"));
    let mut payload_sha256 = [0u8; 32];
    payload_sha256.copy_from_slice(&bytes[48..80]);
    let payload = &bytes[METAL_ARCHIVE_HEADER_BYTES..];
    if payload.len() as u64 != payload_len {
        return Err(MetalArchiveDecodeError::LengthMismatch);
    }
    if compute_sha256(payload) != payload_sha256 {
        return Err(MetalArchiveDecodeError::ChecksumMismatch);
    }
    Ok((
        MetalArchiveHeader {
            schema_version,
            key_sha256,
            payload_len,
            payload_sha256,
        },
        payload,
    ))
}

/// 经临时文件与原子重命名持久化 `MTLBinaryArchive` 文件。
pub fn persist_archive_atomic(
    path: &Path,
    key: &PsoCacheKey,
    payload: &[u8],
) -> Result<(), GpuError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| GpuError::Validation {
            message: format!("create Metal archive dir {}: {e}", parent.display()),
        })?;
    }
    let encoded = encode_archive_file(key, payload);
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("zmba.tmp.{}.{seq}", std::process::id()));
    fs::write(&tmp, &encoded).map_err(|e| GpuError::Validation {
        message: format!("write Metal archive temp {}: {e}", tmp.display()),
    })?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(GpuError::Validation {
            message: format!("rename Metal archive {}: {err}", path.display()),
        });
    }
    Ok(())
}

//! 磁盘 PSO 缓存二进制头部编解码、原子持久化与 Windows `ID3D12PipelineLibrary1` 生命周期封装。
//!
//! 缓存文件按 [`PsoCacheKey`] 全字段（适配器 LUID、PCI ID、驱动版本、着色器包总 SHA-256、
//! 根签名哈希、PSO 描述哈希与格式版本号）与主体 SHA-256 双重校验；任何失配、截断或驱动返回
//! `E_INVALIDARG`/`DXGI_ERROR_DRIVER_INTERNAL_ERROR` 都会自动清空并重建空库；软件回退（WARP）
//! 依 [`zenui_gpu::PsoCachePolicy`] 默认绕过磁盘缓存。

use std::error::Error;
use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use zenui_gpu::{PsoCacheKey, compute_sha256};

/// 磁盘 PSO 缓存文件魔数。
pub const PSO_CACHE_MAGIC: [u8; 8] = *b"ZDX12PSO";

/// 当前磁盘 PSO 缓存二进制头版本号。
pub const PSO_CACHE_SCHEMA_VERSION: u32 = 1;

/// 固定编码头长度：魔数 8 + 版本 4 + LUID 8 + PCI(4×4) 16 + 驱动版本 8 + 3×SHA256 96 + 长度 8 + 主体摘要 32 = 180 字节。
const HEADER_LEN: usize = 8 + 4 + 8 + 16 + 8 + 32 * 3 + 8 + 32;

/// 磁盘 PSO 缓存文件解析或完整性校验失败原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PsoCacheDecodeError {
    /// 文件长度不足固定头或载荷截断。
    Truncated,
    /// 文件魔数不匹配。
    InvalidMagic([u8; 8]),
    /// 缓存键（适配器/驱动/着色器清单/版本）与当前设备不匹配。
    KeyMismatch,
    /// 主体长度字段与文件剩余字节长度不符。
    LengthMismatch,
    /// 主体字节 SHA-256 摘要校验失败。
    BlobChecksumMismatch,
}

impl fmt::Display for PsoCacheDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("PSO cache file is truncated"),
            Self::InvalidMagic(m) => write!(f, "invalid PSO cache magic: {m:?}"),
            Self::KeyMismatch => f.write_str("PSO cache key does not match current device/shaders"),
            Self::LengthMismatch => f.write_str("PSO cache blob length mismatch"),
            Self::BlobChecksumMismatch => f.write_str("PSO cache blob SHA-256 checksum mismatch"),
        }
    }
}

impl Error for PsoCacheDecodeError {}

/// 已解析的磁盘 PSO 缓存文件头。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PsoCacheFileHeader {
    /// 联合缓存键。
    pub key: PsoCacheKey,
    /// 紧随头部之后的 `ID3D12PipelineLibrary1` 序列化主体字节数。
    pub blob_len: u64,
    /// 序列化主体的 SHA-256 摘要。
    pub blob_sha256: [u8; 32],
}

/// 将 [`PsoCacheKey`] 与原始 PSO 库字节编码为带完整 SHA-256 校验的磁盘缓存字节流。
#[must_use]
pub fn encode_pso_cache_file(key: &PsoCacheKey, blob: &[u8]) -> Vec<u8> {
    let blob_sha256 = compute_sha256(blob);
    let mut out = Vec::with_capacity(HEADER_LEN + blob.len());
    out.extend_from_slice(&PSO_CACHE_MAGIC);
    out.extend_from_slice(&key.schema_version.to_le_bytes());
    out.extend_from_slice(&key.adapter_luid.to_le_bytes());
    out.extend_from_slice(&key.vendor_id.to_le_bytes());
    out.extend_from_slice(&key.device_id.to_le_bytes());
    out.extend_from_slice(&key.subsys_id.to_le_bytes());
    out.extend_from_slice(&key.revision.to_le_bytes());
    out.extend_from_slice(&key.driver_version.to_le_bytes());
    out.extend_from_slice(&key.shader_bundle_sha256);
    out.extend_from_slice(&key.root_sig_hash);
    out.extend_from_slice(&key.pso_desc_hash);
    out.extend_from_slice(&(blob.len() as u64).to_le_bytes());
    out.extend_from_slice(&blob_sha256);
    out.extend_from_slice(blob);
    out
}

/// 校验并解码磁盘 PSO 缓存字节流，返回已核对的头部与原始库字节切片。
pub fn decode_pso_cache_file<'a>(
    bytes: &'a [u8],
    expected_key: &PsoCacheKey,
) -> Result<(PsoCacheFileHeader, &'a [u8]), PsoCacheDecodeError> {
    if bytes.len() < HEADER_LEN {
        return Err(PsoCacheDecodeError::Truncated);
    }
    let magic: [u8; 8] = bytes[0..8].try_into().expect("checked HEADER_LEN");
    if magic != PSO_CACHE_MAGIC {
        return Err(PsoCacheDecodeError::InvalidMagic(magic));
    }

    let read_u32 = |off: usize| -> u32 {
        u32::from_le_bytes(bytes[off..off + 4].try_into().expect("checked HEADER_LEN"))
    };
    let read_u64 = |off: usize| -> u64 {
        u64::from_le_bytes(bytes[off..off + 8].try_into().expect("checked HEADER_LEN"))
    };
    let read_hash =
        |off: usize| -> [u8; 32] { bytes[off..off + 32].try_into().expect("checked HEADER_LEN") };

    let key = PsoCacheKey {
        schema_version: read_u32(8),
        adapter_luid: read_u64(12),
        vendor_id: read_u32(20),
        device_id: read_u32(24),
        subsys_id: read_u32(28),
        revision: read_u32(32),
        driver_version: read_u64(36),
        shader_bundle_sha256: read_hash(44),
        root_sig_hash: read_hash(76),
        pso_desc_hash: read_hash(108),
    };
    if key != *expected_key {
        return Err(PsoCacheDecodeError::KeyMismatch);
    }

    let blob_len = read_u64(140);
    let blob_sha256 = read_hash(148);
    let blob = &bytes[HEADER_LEN..];
    if blob.len() as u64 != blob_len {
        return Err(PsoCacheDecodeError::LengthMismatch);
    }
    if compute_sha256(blob) != blob_sha256 {
        return Err(PsoCacheDecodeError::BlobChecksumMismatch);
    }

    Ok((
        PsoCacheFileHeader {
            key,
            blob_len,
            blob_sha256,
        },
        blob,
    ))
}

/// 经同目录临时文件写入后原子替换目标缓存文件，避免崩溃或并发写产生半截缓存。
pub fn persist_pso_cache_atomic(path: &Path, encoded_bytes: &[u8]) -> std::io::Result<()> {
    static NEXT_TMP: AtomicU64 = AtomicU64::new(1);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("pso_cache"));
    let tmp_path = path.with_file_name(format!("{file_name}.{}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        fs::write(&tmp_path, encoded_bytes)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Windows 平台 `ID3D12PipelineLibrary1` 磁盘 PSO 缓存封装。
///
/// 字段声明顺序不可调换：`library` 必须先于 `_backing_blob` 释放，因为 D3D12
/// `CreatePipelineLibrary` 在库整个存活期内直接零拷贝读取该内存切片。
#[cfg(windows)]
pub struct Dx12PipelineLibrary {
    library: windows::Win32::Graphics::Direct3D12::ID3D12PipelineLibrary1,
    _backing_blob: Vec<u8>,
    key: PsoCacheKey,
    policy: zenui_gpu::PsoCachePolicy,
    cache_path: Option<std::path::PathBuf>,
    dirty: bool,
    loaded_from_disk: bool,
    rebuilt_after_mismatch: bool,
}

#[cfg(windows)]
impl Dx12PipelineLibrary {
    /// 打开或新建 `ID3D12PipelineLibrary1`；当 `policy.should_use_disk_cache(adapter)` 为 `false`
    /// （如 WARP）时绕过磁盘并返回 `Ok(None)`；磁盘文件失配、损坏或驱动拒收时自动清空并原地重建空库。
    pub fn open_or_create(
        device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
        adapter: &zenui_gpu::GpuAdapterInfo,
        key: PsoCacheKey,
        policy: zenui_gpu::PsoCachePolicy,
        cache_path: Option<std::path::PathBuf>,
    ) -> Result<Option<Self>, zenui_gpu::GpuError> {
        use windows::Win32::Graphics::Direct3D12::{ID3D12Device1, ID3D12PipelineLibrary1};
        use windows::core::Interface;

        if !policy.should_use_disk_cache(adapter) {
            return Ok(None);
        }
        let Ok(device1) = device.cast::<ID3D12Device1>() else {
            return Ok(None);
        };

        let mut rebuilt_after_mismatch = false;
        let mut backing_blob = Vec::new();
        let mut loaded_from_disk = false;

        if let Some(ref path) = cache_path
            && let Ok(disk_bytes) = fs::read(path)
        {
            match decode_pso_cache_file(&disk_bytes, &key) {
                Ok((_, blob)) if !blob.is_empty() => {
                    backing_blob = blob.to_vec();
                    // SAFETY: `backing_blob` 保持不可变直至 `library` 先于其释放；切片长度精确匹配。
                    let opened: windows::core::Result<ID3D12PipelineLibrary1> =
                        unsafe { device1.CreatePipelineLibrary(&backing_blob) };
                    match opened {
                        Ok(library) => {
                            loaded_from_disk = true;
                            return Ok(Some(Self {
                                library,
                                _backing_blob: backing_blob,
                                key,
                                policy,
                                cache_path,
                                dirty: false,
                                loaded_from_disk,
                                rebuilt_after_mismatch,
                            }));
                        }
                        Err(_) if policy.rebuild_on_mismatch => {
                            let _ = fs::remove_file(path);
                            backing_blob.clear();
                            rebuilt_after_mismatch = true;
                        }
                        Err(err) => {
                            return Err(zenui_gpu::GpuError::Validation {
                                message: format!("CreatePipelineLibrary failed: {err}"),
                            });
                        }
                    }
                }
                Ok(_) => {
                    // 空 blob 无需加载，直接创建空库。
                }
                Err(_) if policy.rebuild_on_mismatch => {
                    let _ = fs::remove_file(path);
                    rebuilt_after_mismatch = true;
                }
                Err(err) => {
                    return Err(zenui_gpu::GpuError::Validation {
                        message: format!("PSO cache file invalid: {err}"),
                    });
                }
            }
        }

        // SAFETY: 传入空切片创建新的空 `ID3D12PipelineLibrary1`；驱动不支持管线库时优雅回退关闭缓存。
        let library: ID3D12PipelineLibrary1 = match unsafe { device1.CreatePipelineLibrary(&[]) } {
            Ok(lib) => lib,
            Err(err)
                if err.code() == windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED
                    || err.code() == windows::Win32::Foundation::E_NOTIMPL =>
            {
                return Ok(None);
            }
            Err(err) => {
                return Err(zenui_gpu::GpuError::Validation {
                    message: format!("CreatePipelineLibrary(empty) failed: {err}"),
                });
            }
        };
        Ok(Some(Self {
            library,
            _backing_blob: backing_blob,
            key,
            policy,
            cache_path,
            dirty: false,
            loaded_from_disk,
            rebuilt_after_mismatch,
        }))
    }

    /// 本次实例是否直接命中了已有磁盘缓存。
    #[must_use]
    pub const fn loaded_from_disk(&self) -> bool {
        self.loaded_from_disk
    }

    /// 本次实例是否在失配/损坏后触发了自动清空重建。
    #[must_use]
    pub const fn rebuilt_after_mismatch(&self) -> bool {
        self.rebuilt_after_mismatch
    }

    /// 尝试按稳定名称从库中加载图形 PSO；未命中或失配返回 `None`。
    pub fn load_graphics_pso(
        &self,
        name: &str,
        desc: &windows::Win32::Graphics::Direct3D12::D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    ) -> Option<windows::Win32::Graphics::Direct3D12::ID3D12PipelineState> {
        let wide = encode_wide_nul(name);
        // SAFETY: `wide` 以 NUL 结尾且在调用期间存活；`desc` 由调用方保证各内部指针有效。
        unsafe {
            self.library
                .LoadGraphicsPipeline(windows::core::PCWSTR::from_raw(wide.as_ptr()), desc)
                .ok()
        }
    }

    /// 尝试按稳定名称从库中加载计算 PSO；未命中或失配返回 `None`。
    pub fn load_compute_pso(
        &self,
        name: &str,
        desc: &windows::Win32::Graphics::Direct3D12::D3D12_COMPUTE_PIPELINE_STATE_DESC,
    ) -> Option<windows::Win32::Graphics::Direct3D12::ID3D12PipelineState> {
        let wide = encode_wide_nul(name);
        // SAFETY: `wide` 以 NUL 结尾且在调用期间存活；`desc` 由调用方保证各内部指针有效。
        unsafe {
            self.library
                .LoadComputePipeline(windows::core::PCWSTR::from_raw(wide.as_ptr()), desc)
                .ok()
        }
    }

    /// 将新建 PSO 存入内存库并标记待持久化（重复名称静默忽略）。
    pub fn store_pso(
        &mut self,
        name: &str,
        pso: &windows::Win32::Graphics::Direct3D12::ID3D12PipelineState,
    ) {
        let wide = encode_wide_nul(name);
        // SAFETY: `wide` 以 NUL 结尾，`pso` 为有效 COM 对象。
        let res = unsafe {
            self.library
                .StorePipeline(windows::core::PCWSTR::from_raw(wide.as_ptr()), pso)
        };
        if res.is_ok() {
            self.dirty = true;
        }
    }

    /// 将内存库序列化并持久化至配置路径（`dirty == false` 时跳过写入）。
    pub fn flush_to_disk(&mut self) -> Result<bool, zenui_gpu::GpuError> {
        let Some(ref path) = self.cache_path else {
            return Ok(false);
        };
        if !self.dirty {
            return Ok(false);
        }
        // SAFETY: 无额外前置条件，返回序列化所需字节数。
        let size = unsafe { self.library.GetSerializedSize() };
        if size == 0 {
            return Ok(false);
        }
        let mut blob = vec![0u8; size];
        // SAFETY: `blob` 具有精确 `size` 字节可写缓冲区，生命周期覆盖整个调用。
        unsafe {
            self.library
                .Serialize(&mut blob)
                .map_err(|err| zenui_gpu::GpuError::Validation {
                    message: format!("ID3D12PipelineLibrary::Serialize failed: {err}"),
                })?;
        }
        let encoded = encode_pso_cache_file(&self.key, &blob);
        if self.policy.atomic_persist {
            persist_pso_cache_atomic(path, &encoded)
        } else {
            fs::write(path, &encoded)
        }
        .map_err(|err| zenui_gpu::GpuError::Validation {
            message: format!("PSO cache disk write failed: {err}"),
        })?;
        self.dirty = false;
        Ok(true)
    }
}

#[cfg(windows)]
fn encode_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_key() -> PsoCacheKey {
        PsoCacheKey {
            adapter_luid: 0x1122_3344_5566_7788,
            vendor_id: 0x10DE,
            device_id: 0x2684,
            subsys_id: 0x1234_5678,
            revision: 0xA1,
            driver_version: 0x001F_0000_000F_1234,
            shader_bundle_sha256: [0x11; 32],
            root_sig_hash: [0x22; 32],
            pso_desc_hash: [0x33; 32],
            schema_version: PSO_CACHE_SCHEMA_VERSION,
        }
    }

    #[test]
    fn pso_cache_codec_roundtrip_and_corruption_rejection() {
        let key = sample_key();
        let payload = b"synthetic-d3d12-pipeline-library-payload";
        let encoded = encode_pso_cache_file(&key, payload);
        let (header, decoded) = decode_pso_cache_file(&encoded, &key).expect("decode valid");
        assert_eq!(header.key, key);
        assert_eq!(header.blob_len, payload.len() as u64);
        assert_eq!(decoded, payload);

        // 任一字段变化（如 shader_bundle_sha256 或 driver_version）必须触发 KeyMismatch。
        let mut wrong_key = key;
        wrong_key.driver_version ^= 1;
        assert_eq!(
            decode_pso_cache_file(&encoded, &wrong_key).unwrap_err(),
            PsoCacheDecodeError::KeyMismatch
        );

        // 篡改主体字节必须触发 BlobChecksumMismatch。
        let mut tampered = encoded.clone();
        *tampered.last_mut().expect("non-empty") ^= 0xFF;
        assert_eq!(
            decode_pso_cache_file(&tampered, &key).unwrap_err(),
            PsoCacheDecodeError::BlobChecksumMismatch
        );

        // 截断必须触发 Truncated / LengthMismatch。
        assert_eq!(
            decode_pso_cache_file(&encoded[..16], &key).unwrap_err(),
            PsoCacheDecodeError::Truncated
        );
        assert_eq!(
            decode_pso_cache_file(&encoded[..encoded.len() - 1], &key).unwrap_err(),
            PsoCacheDecodeError::LengthMismatch
        );
    }

    #[test]
    fn pso_cache_atomic_persist_replaces_existing_file() {
        let dir = std::env::temp_dir().join(format!("zenui-dx12-pso-test-{}", std::process::id()));
        let path = dir.join("cache.zdx12pso");
        let _ = fs::remove_dir_all(&dir);

        let key = sample_key();
        let v1 = encode_pso_cache_file(&key, b"version-1");
        let v2 = encode_pso_cache_file(&key, b"version-2-longer");
        persist_pso_cache_atomic(&path, &v1).expect("persist v1");
        persist_pso_cache_atomic(&path, &v2).expect("persist v2");

        let on_disk = fs::read(&path).expect("read back");
        let (_, blob) = decode_pso_cache_file(&on_disk, &key).expect("decode v2");
        assert_eq!(blob, b"version-2-longer");
        let _ = fs::remove_dir_all(&dir);
    }
}

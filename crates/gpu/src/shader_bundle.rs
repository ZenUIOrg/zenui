//! 离线着色器包完整性清单、DXBC 容器与零售校验和验证及磁盘 PSO 缓存生命周期契约。

use std::error::Error;
use std::fmt;

use crate::adapter::GpuAdapterInfo;
use crate::pipeline::{ShaderArtifactKind, ShaderBackendTarget};

/// DXBC 容器头魔数。
pub const DXBC_MAGIC: [u8; 4] = *b"DXBC";
/// DXIL 签名跳过哨兵（开发模式专用，生产零售加载必须拒收）。
pub const DXBC_BYPASS_DIGEST: [u8; 16] = [0x01; 16];
/// DXIL 预览跳过哨兵（开发模式专用，生产零售加载必须拒收）。
pub const DXBC_PREVIEW_BYPASS_DIGEST: [u8; 16] = [0x02; 16];

/// DXBC 容器最小头部字节数（魔数 4 + 摘要 16 + 版本 4 + 总长 4 + 块数 4）。
const DXBC_HEADER_LEN: usize = 32;
/// `DXIL` 块四字节标识。
const DXIL_FOURCC: [u8; 4] = *b"DXIL";

/// DXBC 容器与零售校验和验证错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DxbcValidationError {
    /// 输入长度小于 DXBC 最小头部或截断。
    Truncated {
        /// 实际字节长度。
        actual: usize,
        /// 最小所需长度。
        expected_min: usize,
    },
    /// 头部魔数不是 `DXBC`。
    InvalidMagic([u8; 4]),
    /// 容器版本不是受支持的 DXBC 1.0。
    UnsupportedVersion {
        /// 主版本号。
        major: u16,
        /// 次版本号。
        minor: u16,
    },
    /// 头部声明的容器总长度与实际字节切片不符。
    LengthMismatch {
        /// 头部声明长度。
        declared: u32,
        /// 实际切片长度。
        actual: usize,
    },
    /// 容器声明的块偏移表越界或块体越界。
    InvalidPartBounds {
        /// 出错块下标。
        part_index: u32,
    },
    /// 容器中缺少 `DXIL` 字节码块。
    MissingDxilPart,
    /// 检测到全零未签名摘要，拒绝加载。
    UnsignedZeroDigest,
    /// 检测到被明令禁止的 `BYPASS` 或 `PREVIEW_BYPASS` 哨兵摘要。
    BypassSentinelRejected,
    /// 复算的 DXBC 零售校验和与头部摘要不匹配。
    ChecksumMismatch {
        /// 头部存储的摘要。
        expected: [u8; 16],
        /// 按字节 `20..end` 复算的摘要。
        computed: [u8; 16],
    },
}

impl fmt::Display for DxbcValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated {
                actual,
                expected_min,
            } => write!(
                f,
                "DXBC container truncated: got {actual} bytes, need at least {expected_min}"
            ),
            Self::InvalidMagic(magic) => write!(f, "invalid DXBC magic: {magic:?}"),
            Self::UnsupportedVersion { major, minor } => {
                write!(f, "unsupported DXBC container version {major}.{minor}")
            }
            Self::LengthMismatch { declared, actual } => write!(
                f,
                "DXBC total size mismatch: header declares {declared}, slice has {actual}"
            ),
            Self::InvalidPartBounds { part_index } => {
                write!(f, "DXBC part {part_index} offset or length out of bounds")
            }
            Self::MissingDxilPart => f.write_str("DXBC container has no DXIL part"),
            Self::UnsignedZeroDigest => f.write_str("DXBC container digest is all-zero (unsigned)"),
            Self::BypassSentinelRejected => {
                f.write_str("DXBC BYPASS / PREVIEW_BYPASS sentinel digest is forbidden")
            }
            Self::ChecksumMismatch { .. } => {
                f.write_str("DXBC retail checksum does not match container header digest")
            }
        }
    }
}

impl Error for DxbcValidationError {}

/// 通过结构与零售校验和验证后的 DXBC 容器摘要信息。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DxbcContainerInfo {
    /// 容器版本号（通常为 `1`）。
    pub version_major: u16,
    /// 容器次版本号（通常为 `0`）。
    pub version_minor: u16,
    /// 块总数。
    pub part_count: u32,
    /// 头部校验通过的 16 字节零售摘要。
    pub digest: [u8; 16],
}

/// 校验离线 DXBC/DXIL 容器：检查 `DXBC` 魔数、头部总长、全部块表边界、`DXIL` 块存在性、
/// 拒绝全零/`BYPASS`/`PREVIEW_BYPASS` 哨兵，并按字节 `20..end` 复算 DXBC 零售校验和。
pub fn validate_dxbc_container(bytes: &[u8]) -> Result<DxbcContainerInfo, DxbcValidationError> {
    if bytes.len() < DXBC_HEADER_LEN {
        return Err(DxbcValidationError::Truncated {
            actual: bytes.len(),
            expected_min: DXBC_HEADER_LEN,
        });
    }
    let magic: [u8; 4] = bytes[0..4].try_into().expect("checked len >= 32");
    if magic != DXBC_MAGIC {
        return Err(DxbcValidationError::InvalidMagic(magic));
    }
    let digest: [u8; 16] = bytes[4..20].try_into().expect("checked len >= 32");
    if digest == [0u8; 16] {
        return Err(DxbcValidationError::UnsignedZeroDigest);
    }
    if digest == DXBC_BYPASS_DIGEST || digest == DXBC_PREVIEW_BYPASS_DIGEST {
        return Err(DxbcValidationError::BypassSentinelRejected);
    }

    let version_major = u16::from_le_bytes([bytes[20], bytes[21]]);
    let version_minor = u16::from_le_bytes([bytes[22], bytes[23]]);
    if version_major != 1 || version_minor != 0 {
        return Err(DxbcValidationError::UnsupportedVersion {
            major: version_major,
            minor: version_minor,
        });
    }
    let declared_size = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    if declared_size as usize != bytes.len() {
        return Err(DxbcValidationError::LengthMismatch {
            declared: declared_size,
            actual: bytes.len(),
        });
    }
    let part_count = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
    let table_end = (part_count as usize)
        .checked_mul(4)
        .and_then(|n| DXBC_HEADER_LEN.checked_add(n))
        .ok_or(DxbcValidationError::Truncated {
            actual: bytes.len(),
            expected_min: usize::MAX,
        })?;
    if bytes.len() < table_end {
        return Err(DxbcValidationError::Truncated {
            actual: bytes.len(),
            expected_min: table_end,
        });
    }

    let mut has_dxil = false;
    for part_index in 0..part_count {
        let off_pos = DXBC_HEADER_LEN + (part_index as usize) * 4;
        let part_offset = u32::from_le_bytes(
            bytes[off_pos..off_pos + 4]
                .try_into()
                .expect("checked table_end"),
        ) as usize;
        let header_end = part_offset
            .checked_add(8)
            .ok_or(DxbcValidationError::InvalidPartBounds { part_index })?;
        if part_offset < table_end || header_end > bytes.len() {
            return Err(DxbcValidationError::InvalidPartBounds { part_index });
        }
        let fourcc: [u8; 4] = bytes[part_offset..part_offset + 4]
            .try_into()
            .expect("checked header_end");
        let part_len = u32::from_le_bytes(
            bytes[part_offset + 4..part_offset + 8]
                .try_into()
                .expect("checked header_end"),
        ) as usize;
        let part_end = header_end
            .checked_add(part_len)
            .ok_or(DxbcValidationError::InvalidPartBounds { part_index })?;
        if part_end > bytes.len() {
            return Err(DxbcValidationError::InvalidPartBounds { part_index });
        }
        if fourcc == DXIL_FOURCC {
            has_dxil = true;
        }
    }
    if !has_dxil {
        return Err(DxbcValidationError::MissingDxilPart);
    }

    let computed = compute_dxbc_checksum(bytes).ok_or(DxbcValidationError::Truncated {
        actual: bytes.len(),
        expected_min: DXBC_HEADER_LEN,
    })?;
    if computed != digest {
        return Err(DxbcValidationError::ChecksumMismatch {
            expected: digest,
            computed,
        });
    }

    Ok(DxbcContainerInfo {
        version_major,
        version_minor,
        part_count,
        digest,
    })
}

/// 按 DXBC 零售校验和规范计算容器字节 `20..end` 的 16 字节修改型 MD5 摘要。
///
/// 与标准 RFC 1321 MD5 的差异在于末块布局与 Windows SDK `dxil.dll` 零售签名一致：
/// 均在末块 `word[0]` 写入 `bit_len = len * 8`、在 `word[15]` 写入 `(len << 1) | 1`；
/// 当剩余字节 `rem < 56` 时尾部字节紧接 `word[0]` 置于 `4..4 + rem` 并以 `0x80` 结尾，
/// 当 `rem >= 56` 时先对尾部加 `0x80` 压缩一块，再以仅含 `word[0]` 与 `word[15]` 的块收尾。
#[must_use]
pub fn compute_dxbc_checksum(bytes: &[u8]) -> Option<[u8; 16]> {
    if bytes.len() < 20 {
        return None;
    }
    let data = &bytes[20..];
    let len_u32 = u32::try_from(data.len()).ok()?;
    let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];

    let (chunks, tail) = data.as_chunks::<64>();
    for chunk in chunks {
        md5_compress(&mut state, chunk);
    }

    let rem = tail.len();
    let bit_len = len_u32.wrapping_mul(8);
    let last_word = len_u32.wrapping_shl(1) | 1;

    if rem >= 56 {
        let mut block1 = [0u8; 64];
        block1[..rem].copy_from_slice(tail);
        block1[rem] = 0x80;
        md5_compress(&mut state, &block1);

        let mut block2 = [0u8; 64];
        block2[0..4].copy_from_slice(&bit_len.to_le_bytes());
        block2[60..64].copy_from_slice(&last_word.to_le_bytes());
        md5_compress(&mut state, &block2);
    } else {
        let mut block = [0u8; 64];
        block[0..4].copy_from_slice(&bit_len.to_le_bytes());
        block[4..4 + rem].copy_from_slice(tail);
        block[4 + rem] = 0x80;
        block[60..64].copy_from_slice(&last_word.to_le_bytes());
        md5_compress(&mut state, &block);
    }

    let mut out = [0u8; 16];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    Some(out)
}

fn md5_compress(state: &mut [u32; 4], block: &[u8; 64]) {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];

    let mut m = [0u32; 16];
    for (i, word) in m.iter_mut().enumerate() {
        *word = u32::from_le_bytes(block[i * 4..i * 4 + 4].try_into().expect("4 bytes"));
    }

    let [mut a, mut b, mut c, mut d] = *state;
    for i in 0..64 {
        let (f, g) = match i {
            0..=15 => ((b & c) | ((!b) & d), i),
            16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
            32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | (!d)), (7 * i) % 16),
        };
        let next_d = c;
        c = b;
        let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
        b = b.wrapping_add(sum.rotate_left(SHIFTS[i]));
        a = d;
        d = next_d;
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
}

/// 计算任意字节切片的标准 FIPS 180-4 SHA-256 摘要（零外部依赖，供离线着色器清单与 PSO 缓存键共享）。
#[must_use]
pub fn compute_sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let (chunks, tail) = data.as_chunks::<64>();
    for chunk in chunks {
        compress(&mut state, chunk);
    }

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut last = [0u8; 64];
    last[..tail.len()].copy_from_slice(tail);
    last[tail.len()] = 0x80;
    if tail.len() >= 56 {
        compress(&mut state, &last);
        last.fill(0);
    }
    last[56..64].copy_from_slice(&bit_len.to_be_bytes());
    compress(&mut state, &last);

    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// 将 32 字节 SHA-256 格式化为 64 字符小写十六进制字符串。
#[must_use]
pub fn format_sha256_hex(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in digest {
        out.push(HEX[usize::from(b >> 4)] as char);
        out.push(HEX[usize::from(b & 0x0f)] as char);
    }
    out
}

/// 解析 64 字符十六进制 SHA-256 字符串；长度或字符非法时返回 `None`。
#[must_use]
pub fn parse_sha256_hex(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = nibble(bytes[i * 2])?;
        let lo = nibble(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

/// 离线着色器包中的单个制品元数据记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderBundleEntry {
    /// 着色器逻辑名称（如 `filter_blur`、`sdf_quad`）。
    pub name: String,
    /// 目标后端。
    pub target: ShaderBackendTarget,
    /// 制品形态。
    pub artifact_kind: ShaderArtifactKind,
    /// 源 WGSL 内容的 SHA-256。
    pub wgsl_sha256: [u8; 32],
    /// 产出制品的 SHA-256。
    pub artifact_sha256: [u8; 32],
    /// 制品字节长度。
    pub byte_len: u32,
}

/// 离线着色器包完整性清单。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderBundleManifest {
    /// 清单格式版本号。
    pub schema_version: u32,
    /// 整包总 SHA-256 摘要（进入磁盘 PSO 缓存联合键）。
    pub bundle_sha256: [u8; 32],
    /// 包内全部着色器制品条目。
    pub entries: Vec<ShaderBundleEntry>,
}

/// 磁盘 PSO 缓存（`ID3D12PipelineLibrary1` / `MTLBinaryArchive` / Vulkan Pipeline Cache）的完整联合键。
///
/// 任一字段变化都会触发缓存键失配并清空重建，防止驱动或着色器版本漂移导致未定义行为。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PsoCacheKey {
    /// 适配器本地唯一标识符（LUID）。
    pub adapter_luid: u64,
    /// PCI 厂商 ID。
    pub vendor_id: u32,
    /// PCI 设备 ID。
    pub device_id: u32,
    /// PCI 子系统 ID。
    pub subsys_id: u32,
    /// PCI 修订号。
    pub revision: u32,
    /// 驱动版本号（编码为 64 位整数）。
    pub driver_version: u64,
    /// 离线着色器包总 SHA-256。
    pub shader_bundle_sha256: [u8; 32],
    /// 根签名 / 绑定布局哈希。
    pub root_sig_hash: [u8; 32],
    /// PSO 描述哈希。
    pub pso_desc_hash: [u8; 32],
    /// 缓存文件格式版本号。
    pub schema_version: u32,
}

/// 磁盘 PSO 缓存生命周期策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PsoCachePolicy {
    /// 软件回退适配器（WARP）默认绕过磁盘缓存。
    pub bypass_on_fallback: bool,
    /// 写入磁盘时采用临时文件加原子替换，防止崩溃截断损坏缓存。
    pub atomic_persist: bool,
    /// 键或驱动校验失配时自动清空并原地重建。
    pub rebuild_on_mismatch: bool,
}

impl Default for PsoCachePolicy {
    fn default() -> Self {
        Self {
            bypass_on_fallback: true,
            atomic_persist: true,
            rebuild_on_mismatch: true,
        }
    }
}

impl PsoCachePolicy {
    /// 判断给定适配器是否允许读写磁盘 PSO 缓存（WARP 默认返回 `false`）。
    #[must_use]
    pub const fn should_use_disk_cache(self, adapter: &GpuAdapterInfo) -> bool {
        !(self.bypass_on_fallback && adapter.fallback)
    }
}

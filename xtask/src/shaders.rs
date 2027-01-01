//! 离线 AOT 着色器管线编排（`xtask --features shaders build-shaders` / `check-shaders [--verify-dxc]`）。
//!
//! 职责：
//! - 以 `crates/render/shaders/shader_catalog.json` 为单一真源，组装全部生产 WGSL（统一 LF 规范化）；
//! - 调用 [`crate::shaders_compile::lower_wgsl_module`] 将每份着色器下沉至 HLSL SM 6.0、MSL 2.3 与
//!   SPIR-V 1.3，并校验 `fake_missing_bindings: false`、零 `arrayLength()` 与零比较采样器不变式；
//! - `build`：调用本机 Windows SDK `dxc.exe` 编译全部入口至 `.dxil`，校验 DXBC 零售校验和，
//!   落盘 `.dxil` / `.msl` / `.spv`、`manifest.json` 与 `crates/render/src/gpu/aot_shaders.rs`；
//! - `check`：全平台只读校验（无需 `dxc.exe`），核对目录完备性（零孤立 `.wgsl` / 零残留制品）、
//!   重算 WGSL/HLSL/MSL/SPIR-V/绑定清单/总包 SHA-256、逐个复算 `.dxil` 零售校验和与 `PSV0` 采样器
//!   空间约束，并核对 `manifest.json` 与 `aot_shaders.rs` 逐字节一致；开启 `--verify-dxc` 时额外在
//!   临时目录复编全部 HLSL 入口以证实 `dxc.exe` 可无误重建。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zenui_gpu::{
    AotBindingManifest, HlslAotBindingMap, HlslBindingTarget, HlslSamplerBindingTarget,
    MslAotEntryPointMap, MslBindingTarget, SpirvAotBindingMap, SpirvBindingTarget, compute_sha256,
    format_sha256_hex, parse_sha256_hex, validate_dxbc_container,
};

use crate::shaders_compile::{
    CatalogShaderSpec, LoweredShader, Psv0AuditSummary, ShaderCatalog, compile_hlsl_entry_to_dxil,
    find_dxc, lower_wgsl_module, validate_dxil_psv0_samplers, verify_shader_psv_contract,
};

const CATALOG_REL_PATH: &str = "crates/render/shaders/shader_catalog.json";
const NAGA_VERSION: &str = "30.0.2";
const HLSL_SHADER_MODEL: &str = "6.0";
const MSL_VERSION: &str = "2.3";
const SPIRV_VERSION: &str = "1.3";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct AotManifestJson {
    schema_version: u32,
    naga_version: String,
    hlsl_shader_model: String,
    msl_version: String,
    spirv_version: String,
    bundle_sha256: String,
    shaders: Vec<AotShaderRecord>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct AotShaderRecord {
    name: String,
    wgsl_sha256: String,
    hlsl_sha256: String,
    artifact_sha256: String,
    dxil: Vec<AotDxilRecord>,
    msl: AotFileRecord,
    spirv: AotFileRecord,
    bindings: AotBindingManifestJson,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct AotDxilRecord {
    stage: String,
    wgsl_entry: String,
    hlsl_entry: String,
    msl_entry: String,
    path: String,
    sha256: String,
    byte_len: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct AotFileRecord {
    path: String,
    sha256: String,
    byte_len: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct AotBindingManifestJson {
    hlsl: HlslAotBindingMapJson,
    msl_entries: Vec<MslAotEntryPointMapJson>,
    spirv: SpirvAotBindingMapJson,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct HlslAotBindingMapJson {
    bindings: Vec<HlslBindingTargetJson>,
    samplers: Vec<HlslSamplerBindingTargetJson>,
    immediates_target: Option<(u8, u32)>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct HlslBindingTargetJson {
    group: u32,
    binding: u32,
    space: u8,
    register: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct HlslSamplerBindingTargetJson {
    group: u32,
    binding: u32,
    index_buffer_space: u8,
    index_buffer_register: u32,
    heap_slot: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct MslAotEntryPointMapJson {
    entry_point: String,
    resources: Vec<MslBindingTargetJson>,
    sizes_buffer_slot: Option<u8>,
    dummy_sizes_buffer_min_bytes: u32,
    immediates_buffer_slot: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct MslBindingTargetJson {
    group: u32,
    binding: u32,
    buffer_slot: Option<u8>,
    texture_slot: Option<u8>,
    sampler_slot: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct SpirvAotBindingMapJson {
    bindings: Vec<SpirvBindingTargetJson>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct SpirvBindingTargetJson {
    group: u32,
    binding: u32,
}

impl From<&AotBindingManifest> for AotBindingManifestJson {
    fn from(m: &AotBindingManifest) -> Self {
        Self {
            hlsl: HlslAotBindingMapJson {
                bindings: m
                    .hlsl
                    .bindings
                    .iter()
                    .map(|b| HlslBindingTargetJson {
                        group: b.group,
                        binding: b.binding,
                        space: b.space,
                        register: b.register,
                    })
                    .collect(),
                samplers: m
                    .hlsl
                    .samplers
                    .iter()
                    .map(|s| HlslSamplerBindingTargetJson {
                        group: s.group,
                        binding: s.binding,
                        index_buffer_space: s.index_buffer_space,
                        index_buffer_register: s.index_buffer_register,
                        heap_slot: s.heap_slot,
                    })
                    .collect(),
                immediates_target: m.hlsl.immediates_target,
            },
            msl_entries: m
                .msl_entries
                .iter()
                .map(|e| MslAotEntryPointMapJson {
                    entry_point: e.entry_point.clone(),
                    resources: e
                        .resources
                        .iter()
                        .map(|r| MslBindingTargetJson {
                            group: r.group,
                            binding: r.binding,
                            buffer_slot: r.buffer_slot,
                            texture_slot: r.texture_slot,
                            sampler_slot: r.sampler_slot,
                        })
                        .collect(),
                    sizes_buffer_slot: e.sizes_buffer_slot,
                    dummy_sizes_buffer_min_bytes: e.dummy_sizes_buffer_min_bytes,
                    immediates_buffer_slot: e.immediates_buffer_slot,
                })
                .collect(),
            spirv: SpirvAotBindingMapJson {
                bindings: m
                    .spirv
                    .bindings
                    .iter()
                    .map(|b| SpirvBindingTargetJson {
                        group: b.group,
                        binding: b.binding,
                    })
                    .collect(),
            },
        }
    }
}

impl AotBindingManifestJson {
    fn to_gpu_manifest(&self) -> AotBindingManifest {
        AotBindingManifest {
            hlsl: HlslAotBindingMap {
                bindings: self
                    .hlsl
                    .bindings
                    .iter()
                    .map(|b| HlslBindingTarget {
                        group: b.group,
                        binding: b.binding,
                        space: b.space,
                        register: b.register,
                    })
                    .collect(),
                samplers: self
                    .hlsl
                    .samplers
                    .iter()
                    .map(|s| HlslSamplerBindingTarget {
                        group: s.group,
                        binding: s.binding,
                        index_buffer_space: s.index_buffer_space,
                        index_buffer_register: s.index_buffer_register,
                        heap_slot: s.heap_slot,
                    })
                    .collect(),
                immediates_target: self.hlsl.immediates_target,
            },
            msl_entries: self
                .msl_entries
                .iter()
                .map(|e| MslAotEntryPointMap {
                    entry_point: e.entry_point.clone(),
                    resources: e
                        .resources
                        .iter()
                        .map(|r| MslBindingTarget {
                            group: r.group,
                            binding: r.binding,
                            buffer_slot: r.buffer_slot,
                            texture_slot: r.texture_slot,
                            sampler_slot: r.sampler_slot,
                        })
                        .collect(),
                    sizes_buffer_slot: e.sizes_buffer_slot,
                    dummy_sizes_buffer_min_bytes: e.dummy_sizes_buffer_min_bytes,
                    immediates_buffer_slot: e.immediates_buffer_slot,
                })
                .collect(),
            spirv: SpirvAotBindingMap {
                bindings: self
                    .spirv
                    .bindings
                    .iter()
                    .map(|b| SpirvBindingTarget {
                        group: b.group,
                        binding: b.binding,
                    })
                    .collect(),
            },
        }
    }
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!(
            "zenui-xtask-{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir)
            .map_err(|err| format!("创建临时目录 {} 失败: {err}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn workspace_root() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "无法定位工作区根目录".to_owned())
}

fn load_catalog(root: &Path) -> Result<ShaderCatalog, String> {
    let path = root.join(CATALOG_REL_PATH);
    let text = fs::read_to_string(&path)
        .map_err(|err| format!("读取着色器目录 {} 失败: {err}", path.display()))?;
    let catalog: ShaderCatalog = serde_json::from_str(&text)
        .map_err(|err| format!("解析着色器目录 {} 失败: {err}", path.display()))?;
    if catalog.schema_version != 1 {
        return Err(format!(
            "不支持的 shader_catalog.json schema_version={}",
            catalog.schema_version
        ));
    }
    let mut names = BTreeSet::new();
    for spec in &catalog.shaders {
        if spec.name.is_empty()
            || !spec
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(format!("非法着色器逻辑名 `{}`", spec.name));
        }
        if !names.insert(spec.name.as_str()) {
            return Err(format!(
                "shader_catalog.json 存在重复着色器 `{}`",
                spec.name
            ));
        }
        if spec.parts.is_empty() {
            return Err(format!("着色器 `{}` 缺少 parts 声明", spec.name));
        }
    }
    Ok(catalog)
}

fn normalize_lf(input: &str) -> String {
    if input.contains('\r') {
        input.replace("\r\n", "\n")
    } else {
        input.to_owned()
    }
}

fn assemble_wgsl(wgsl_root: &Path, spec: &CatalogShaderSpec) -> Result<String, String> {
    let mut out = String::new();
    if let Some(preamble) = &spec.preamble {
        out.push_str(&normalize_lf(preamble));
    }
    for part in &spec.parts {
        let part_path = wgsl_root.join(part);
        let text = fs::read_to_string(&part_path).map_err(|err| {
            format!(
                "{}: 读取 WGSL 片段 {} 失败: {err}",
                spec.name,
                part_path.display()
            )
        })?;
        out.push_str(&normalize_lf(&text));
    }
    Ok(out)
}

/// 确认 `wgsl_root` 下不存在未被 `shader_catalog.json` 引用的孤立 `.wgsl` 源文件。
fn verify_no_orphaned_wgsl(wgsl_root: &Path, catalog: &ShaderCatalog) -> Result<(), String> {
    let mut referenced = BTreeSet::new();
    for spec in &catalog.shaders {
        for part in &spec.parts {
            referenced.insert(part.as_str());
        }
    }
    let mut orphaned = Vec::new();
    let entries = fs::read_dir(wgsl_root)
        .map_err(|err| format!("读取 WGSL 目录 {} 失败: {err}", wgsl_root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("遍历 WGSL 目录失败: {err}"))?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("wgsl") {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| format!("非法文件名: {}", path.display()))?;
            if !referenced.contains(file_name) {
                orphaned.push(file_name.to_owned());
            }
        }
    }
    orphaned.sort();
    if !orphaned.is_empty() {
        return Err(format!(
            "检测到未纳入 shader_catalog.json 的孤立 WGSL 文件: {}",
            orphaned.join(", ")
        ));
    }
    Ok(())
}

/// 扫描 `aot_root/{dxil,msl,spv}` 并返回全部相对路径（`/` 分隔）。
fn list_aot_files(aot_root: &Path) -> Result<BTreeSet<String>, String> {
    let mut found = BTreeSet::new();
    for sub in ["dxil", "msl", "spv"] {
        let dir = aot_root.join(sub);
        if !dir.is_dir() {
            continue;
        }
        let entries = fs::read_dir(&dir)
            .map_err(|err| format!("读取 AOT 目录 {} 失败: {err}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|err| format!("遍历 AOT 目录失败: {err}"))?;
            let path = entry.path();
            if path.is_file() {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| format!("非法 AOT 文件名: {}", path.display()))?;
                found.insert(format!("{sub}/{name}"));
            }
        }
    }
    Ok(found)
}

fn stage_label(stage: naga::ShaderStage) -> Result<&'static str, String> {
    match stage {
        naga::ShaderStage::Vertex => Ok("vertex"),
        naga::ShaderStage::Fragment => Ok("fragment"),
        naga::ShaderStage::Compute => Ok("compute"),
        other => Err(format!("不支持的阶段 {other:?}")),
    }
}

fn compute_shader_artifact_sha256(
    name: &str,
    wgsl_sha256: &str,
    hlsl_sha256: &str,
    dxil: &[AotDxilRecord],
    msl: &AotFileRecord,
    spirv: &AotFileRecord,
    bindings: &AotBindingManifestJson,
) -> Result<[u8; 32], String> {
    let bindings_json = serde_json::to_string(bindings)
        .map_err(|err| format!("{name}: 序列化绑定表失败: {err}"))?;
    let mut payload = String::new();
    payload.push_str("zenui-aot-shader-v1\n");
    payload.push_str(name);
    payload.push('\n');
    payload.push_str(wgsl_sha256);
    payload.push('\n');
    payload.push_str(hlsl_sha256);
    payload.push('\n');
    for d in dxil {
        payload.push_str(&format!(
            "dxil:{}:{}:{}:{}:{}:{}:{}\n",
            d.stage, d.wgsl_entry, d.hlsl_entry, d.msl_entry, d.path, d.sha256, d.byte_len
        ));
    }
    payload.push_str(&format!(
        "msl:{}:{}:{}\n",
        msl.path, msl.sha256, msl.byte_len
    ));
    payload.push_str(&format!(
        "spv:{}:{}:{}\n",
        spirv.path, spirv.sha256, spirv.byte_len
    ));
    payload.push_str(&bindings_json);
    payload.push('\n');
    Ok(compute_sha256(payload.as_bytes()))
}

fn compute_bundle_sha256(shaders: &[AotShaderRecord]) -> [u8; 32] {
    let mut payload = String::new();
    payload.push_str("zenui-aot-bundle-v1\n");
    payload.push_str(NAGA_VERSION);
    payload.push('\n');
    payload.push_str(HLSL_SHADER_MODEL);
    payload.push('\n');
    payload.push_str(MSL_VERSION);
    payload.push('\n');
    payload.push_str(SPIRV_VERSION);
    payload.push('\n');
    for s in shaders {
        payload.push_str(&s.name);
        payload.push(':');
        payload.push_str(&s.artifact_sha256);
        payload.push('\n');
    }
    compute_sha256(payload.as_bytes())
}

fn format_sha_expr(hex: &str) -> Result<String, String> {
    if parse_sha256_hex(hex).is_none() || hex.len() != 64 {
        return Err(format!("非法 SHA-256 十六进制摘要 `{hex}`"));
    }
    Ok(format!("sha(b\"{hex}\")"))
}

fn generate_aot_rust_module(
    catalog: &ShaderCatalog,
    manifest: &AotManifestJson,
) -> Result<String, String> {
    let spec_by_name: std::collections::BTreeMap<&str, &CatalogShaderSpec> = catalog
        .shaders
        .iter()
        .map(|s| (s.name.as_str(), s))
        .collect();
    let bundle_expr = format_sha_expr(&manifest.bundle_sha256)?;

    let mut out = String::new();
    out.push_str("// @generated by `cargo run -p xtask --features shaders -- build-shaders`. Do not edit manually.\n");
    out.push_str(
        "//! 离线多后端 AOT 着色器制品表与完整性摘要（由 `xtask --features shaders build-shaders` 自动生成）。\n",
    );
    out.push_str("//!\n");
    out.push_str("//! 按目标平台条件嵌入对应原生字节码（Windows 嵌入 `.dxil`、macOS 嵌入 `.msl`、Linux 嵌入 `.spv`），\n");
    out.push_str("//! 避免跨平台二进制体积膨胀；非 Windows 过渡期保留源 WGSL 供 `WgpuDevice` 消费（Windows 置 `None`）。\n\n");
    out.push_str("use zenui_gpu::AotShaderPayload;\n\n");

    out.push_str("macro_rules! platform_dxil {\n");
    out.push_str("    ($path:literal) => {{\n");
    out.push_str("        #[cfg(target_os = \"windows\")]\n");
    out.push_str("        {\n");
    out.push_str("            Some(include_bytes!($path).as_slice())\n");
    out.push_str("        }\n");
    out.push_str("        #[cfg(not(target_os = \"windows\"))]\n");
    out.push_str("        {\n");
    out.push_str("            None\n");
    out.push_str("        }\n");
    out.push_str("    }};\n");
    out.push_str("}\n\n");

    out.push_str("macro_rules! platform_msl {\n");
    out.push_str("    ($path:literal) => {{\n");
    out.push_str("        #[cfg(target_os = \"macos\")]\n");
    out.push_str("        {\n");
    out.push_str("            Some(include_str!($path))\n");
    out.push_str("        }\n");
    out.push_str("        #[cfg(not(target_os = \"macos\"))]\n");
    out.push_str("        {\n");
    out.push_str("            None\n");
    out.push_str("        }\n");
    out.push_str("    }};\n");
    out.push_str("}\n\n");

    out.push_str("macro_rules! platform_spirv {\n");
    out.push_str("    ($path:literal) => {{\n");
    out.push_str("        #[cfg(not(any(target_os = \"windows\", target_os = \"macos\")))]\n");
    out.push_str("        {\n");
    out.push_str("            Some(include_bytes!($path).as_slice())\n");
    out.push_str("        }\n");
    out.push_str("        #[cfg(any(target_os = \"windows\", target_os = \"macos\"))]\n");
    out.push_str("        {\n");
    out.push_str("            None\n");
    out.push_str("        }\n");
    out.push_str("    }};\n");
    out.push_str("}\n\n");

    out.push_str("macro_rules! platform_wgsl {\n");
    out.push_str("    ($expr:expr) => {{\n");
    out.push_str("        #[cfg(not(target_os = \"windows\"))]\n");
    out.push_str("        {\n");
    out.push_str("            Some($expr)\n");
    out.push_str("        }\n");
    out.push_str("        #[cfg(target_os = \"windows\")]\n");
    out.push_str("        {\n");
    out.push_str("            None\n");
    out.push_str("        }\n");
    out.push_str("    }};\n");
    out.push_str("}\n\n");

    out.push_str("const fn hex_nibble(b: u8) -> u8 {\n");
    out.push_str("    match b {\n");
    out.push_str("        b'0'..=b'9' => b - b'0',\n");
    out.push_str("        b'a'..=b'f' => b - b'a' + 10,\n");
    out.push_str("        _ => panic!(\"invalid hex digit\"),\n");
    out.push_str("    }\n");
    out.push_str("}\n\n");
    out.push_str("const fn sha(hex: &[u8; 64]) -> [u8; 32] {\n");
    out.push_str("    let mut out = [0u8; 32];\n");
    out.push_str("    let mut i = 0;\n");
    out.push_str("    while i < 32 {\n");
    out.push_str("        out[i] = (hex_nibble(hex[i * 2]) << 4) | hex_nibble(hex[i * 2 + 1]);\n");
    out.push_str("        i += 1;\n");
    out.push_str("    }\n");
    out.push_str("    out\n");
    out.push_str("}\n\n");
    out.push_str("/// 离线 AOT 着色器包整包 SHA-256 摘要（用于磁盘 PSO 缓存联合键）。\n");
    out.push_str(&format!(
        "pub const BUNDLE_SHA256: [u8; 32] =\n    {bundle_expr};\n\n"
    ));
    out.push_str("/// 离线 AOT 目录登记的生产着色器总数（不受 feature 裁剪影响）。\n");
    out.push_str(&format!(
        "pub const TOTAL_CATALOG_SHADERS: usize = {};\n\n",
        manifest.shaders.len()
    ));
    out.push_str(
        "/// 当前构建是否嵌入纯 GL10 高斯阴影回退着色器（需启用 `shadows`，非 Windows 始终启用，Windows 另需 `shadow-blur-gl10`）。\n",
    );
    out.push_str("pub const HAS_SHADOW_BLUR_GL10: bool = cfg!(all(\n");
    out.push_str("    feature = \"shadows\",\n");
    out.push_str("    any(not(target_os = \"windows\"), feature = \"shadow-blur-gl10\")\n");
    out.push_str("));\n\n");

    out.push_str("/// 单个阶段 DXIL 入口的离线字节码与完整性元数据。\n");
    out.push_str("#[derive(Clone, Copy, Debug)]\n");
    out.push_str("pub struct AotDxilEntry {\n");
    out.push_str("    /// 阶段标识（`vertex` / `fragment` / `compute`）。\n");
    out.push_str("    pub stage: &'static str,\n");
    out.push_str("    /// WGSL 入口函数名。\n");
    out.push_str("    pub wgsl_entry: &'static str,\n");
    out.push_str("    /// HLSL SM 6.0 入口函数名。\n");
    out.push_str("    pub hlsl_entry: &'static str,\n");
    out.push_str("    /// MSL 入口函数名。\n");
    out.push_str("    pub msl_entry: &'static str,\n");
    out.push_str("    /// Windows 平台嵌入的 DXIL 字节码。\n");
    out.push_str("    pub dxil: Option<&'static [u8]>,\n");
    out.push_str("    /// DXIL 字节码 SHA-256 摘要。\n");
    out.push_str("    pub dxil_sha256: [u8; 32],\n");
    out.push_str("}\n\n");

    out.push_str("/// 单份离线 AOT 着色器的多后端静态条目。\n");
    out.push_str("#[derive(Clone, Copy, Debug)]\n");
    out.push_str("pub struct AotShaderEntry {\n");
    out.push_str("    /// 着色器逻辑名。\n");
    out.push_str("    pub name: &'static str,\n");
    out.push_str("    /// 规范化源 WGSL 的 SHA-256。\n");
    out.push_str("    pub wgsl_sha256: [u8; 32],\n");
    out.push_str("    /// 该着色器全后端制品联合 SHA-256。\n");
    out.push_str("    pub artifact_sha256: [u8; 32],\n");
    out.push_str("    /// 该着色器全部阶段的 DXIL 条目列表。\n");
    out.push_str("    pub dxil_entries: &'static [AotDxilEntry],\n");
    out.push_str("    /// macOS 平台嵌入的 MSL 源码。\n");
    out.push_str("    pub msl: Option<&'static str>,\n");
    out.push_str("    /// Linux/Vulkan 平台嵌入的 SPIR-V 字节流。\n");
    out.push_str("    pub spirv: Option<&'static [u8]>,\n");
    out.push_str("    /// 过渡期 `wgpu` 后端消费的源 WGSL。\n");
    out.push_str("    pub wgsl: Option<&'static str>,\n");
    out.push_str("}\n\n");

    out.push_str("impl AotShaderEntry {\n");
    out.push_str(
        "    /// 按指定顶点与片元 WGSL 入口名构造 [`AotShaderPayload`]（支持多片元入口着色器）。\n",
    );
    out.push_str("    #[must_use]\n");
    out.push_str("    pub fn payload_for_entries(\n");
    out.push_str("        &self,\n");
    out.push_str("        vs_entry: Option<&str>,\n");
    out.push_str("        fs_entry: Option<&str>,\n");
    out.push_str("    ) -> AotShaderPayload<'static> {\n");
    out.push_str("        let find = |stage: &str, entry: Option<&str>| {\n");
    out.push_str("            let entry_name = entry?;\n");
    out.push_str("            let item = self\n");
    out.push_str("                .dxil_entries\n");
    out.push_str("                .iter()\n");
    out.push_str(
        "                .find(|item| item.stage == stage && item.wgsl_entry == entry_name)?;\n",
    );
    out.push_str("            Some((item.dxil?, item.dxil_sha256))\n");
    out.push_str("        };\n");
    out.push_str("        let vs = find(\"vertex\", vs_entry);\n");
    out.push_str("        let ps = find(\"fragment\", fs_entry);\n");
    out.push_str("        AotShaderPayload {\n");
    out.push_str("            name: self.name,\n");
    out.push_str("            dxil_vs: vs.map(|(b, _)| b),\n");
    out.push_str("            dxil_vs_sha256: vs.map(|(_, h)| h),\n");
    out.push_str("            dxil_ps: ps.map(|(b, _)| b),\n");
    out.push_str("            dxil_ps_sha256: ps.map(|(_, h)| h),\n");
    out.push_str("            dxil_cs: None,\n");
    out.push_str("            dxil_cs_sha256: None,\n");
    out.push_str("            msl: self.msl,\n");
    out.push_str("            spirv: self.spirv,\n");
    out.push_str("            wgsl: self.wgsl,\n");
    out.push_str("        }\n");
    out.push_str("    }\n\n");
    out.push_str("    /// 为标准单顶点+单片元着色器构造 [`AotShaderPayload`]。\n");
    out.push_str("    #[must_use]\n");
    out.push_str("    pub fn payload(&self) -> AotShaderPayload<'static> {\n");
    out.push_str("        let first = |stage: &str| {\n");
    out.push_str(
        "            let item = self.dxil_entries.iter().find(|item| item.stage == stage)?;\n",
    );
    out.push_str("            Some((item.dxil?, item.dxil_sha256))\n");
    out.push_str("        };\n");
    out.push_str("        let vs = first(\"vertex\");\n");
    out.push_str("        let ps = first(\"fragment\");\n");
    out.push_str("        let cs = first(\"compute\");\n");
    out.push_str("        AotShaderPayload {\n");
    out.push_str("            name: self.name,\n");
    out.push_str("            dxil_vs: vs.map(|(b, _)| b),\n");
    out.push_str("            dxil_vs_sha256: vs.map(|(_, h)| h),\n");
    out.push_str("            dxil_ps: ps.map(|(b, _)| b),\n");
    out.push_str("            dxil_ps_sha256: ps.map(|(_, h)| h),\n");
    out.push_str("            dxil_cs: cs.map(|(b, _)| b),\n");
    out.push_str("            dxil_cs_sha256: cs.map(|(_, h)| h),\n");
    out.push_str("            msl: self.msl,\n");
    out.push_str("            spirv: self.spirv,\n");
    out.push_str("            wgsl: self.wgsl,\n");
    out.push_str("        }\n");
    out.push_str("    }\n");
    out.push_str("}\n\n");

    struct ShaderConstEntry {
        name: String,
        feature: Option<String>,
        any_features: Vec<String>,
        windows_feature: Option<String>,
    }

    let mut const_entries: Vec<ShaderConstEntry> = Vec::with_capacity(manifest.shaders.len());
    for rec in &manifest.shaders {
        let spec = spec_by_name
            .get(rec.name.as_str())
            .ok_or_else(|| format!("目录缺少着色器 `{}`", rec.name))?;
        let const_name = rec.name.to_ascii_uppercase();
        const_entries.push(ShaderConstEntry {
            name: const_name.clone(),
            feature: spec.feature.clone(),
            any_features: spec.any_features.clone(),
            windows_feature: spec.windows_feature.clone(),
        });

        let wgsl_sha = format_sha_expr(&rec.wgsl_sha256)?;
        let art_sha = format_sha_expr(&rec.artifact_sha256)?;

        let mut wgsl_expr_parts = Vec::new();
        if let Some(preamble) = &spec.preamble {
            wgsl_expr_parts.push(format!("{preamble:?}"));
        }
        for part in &spec.parts {
            wgsl_expr_parts.push(format!("include_str!({part:?})"));
        }
        let wgsl_expr = if wgsl_expr_parts.len() == 1 {
            wgsl_expr_parts[0].clone()
        } else {
            let joined = wgsl_expr_parts.join(",\n        ");
            format!("concat!(\n        {joined},\n    )")
        };

        out.push_str(&format!("/// 离线 AOT 着色器 `{}`。\n", rec.name));
        if let Some(cfg_attr) = format_shader_cfg_attr(
            spec.feature.as_deref(),
            &spec.any_features,
            spec.windows_feature.as_deref(),
            "",
        ) {
            out.push_str(&cfg_attr);
            out.push('\n');
        }
        out.push_str(&format!(
            "pub const {const_name}: AotShaderEntry = AotShaderEntry {{\n"
        ));
        out.push_str(&format!("    name: {:?},\n", rec.name));
        out.push_str(&format!("    wgsl_sha256: {wgsl_sha},\n"));
        out.push_str(&format!("    artifact_sha256: {art_sha},\n"));
        let single_dxil = rec.dxil.len() == 1;
        let field_indent = if single_dxil {
            "        "
        } else {
            "            "
        };
        if single_dxil {
            out.push_str("    dxil_entries: &[AotDxilEntry {\n");
        } else {
            out.push_str("    dxil_entries: &[\n");
        }
        for d in &rec.dxil {
            let d_sha = format_sha_expr(&d.sha256)?;
            let rel_path = format!("../../shaders/aot/{}", d.path);
            if !single_dxil {
                out.push_str("        AotDxilEntry {\n");
            }
            out.push_str(&format!("{field_indent}stage: {:?},\n", d.stage));
            out.push_str(&format!("{field_indent}wgsl_entry: {:?},\n", d.wgsl_entry));
            out.push_str(&format!("{field_indent}hlsl_entry: {:?},\n", d.hlsl_entry));
            out.push_str(&format!("{field_indent}msl_entry: {:?},\n", d.msl_entry));
            let dxil_line = format!("{field_indent}dxil: platform_dxil!({rel_path:?}),");
            if dxil_line.len() > 100 {
                out.push_str(&format!(
                    "{field_indent}dxil: platform_dxil!(\n{field_indent}    {rel_path:?}\n{field_indent}),\n"
                ));
            } else {
                out.push_str(&dxil_line);
                out.push('\n');
            }
            out.push_str(&format!("{field_indent}dxil_sha256: {d_sha},\n"));
            if single_dxil {
                out.push_str("    }],\n");
            } else {
                out.push_str("        },\n");
            }
        }
        if !single_dxil {
            out.push_str("    ],\n");
        }
        let msl_rel = format!("../../shaders/aot/{}", rec.msl.path);
        let spv_rel = format!("../../shaders/aot/{}", rec.spirv.path);
        out.push_str(&format!("    msl: platform_msl!({msl_rel:?}),\n"));
        out.push_str(&format!("    spirv: platform_spirv!({spv_rel:?}),\n"));
        out.push_str(&format!("    wgsl: platform_wgsl!({wgsl_expr}),\n"));
        out.push_str("};\n\n");
    }

    out.push_str("/// 全部离线 AOT 生产着色器条目表（按逻辑名排序）。\n");
    out.push_str("pub const ALL_SHADERS: &[&AotShaderEntry] = &[\n");
    for entry in &const_entries {
        if let Some(cfg_attr) = format_shader_cfg_attr(
            entry.feature.as_deref(),
            &entry.any_features,
            entry.windows_feature.as_deref(),
            "    ",
        ) {
            out.push_str(&cfg_attr);
            out.push('\n');
        }
        out.push_str(&format!("    &{},\n", entry.name));
    }
    out.push_str("];\n");

    Ok(out)
}

fn format_shader_cfg_attr(
    feature: Option<&str>,
    any_features: &[String],
    windows_feature: Option<&str>,
    indent: &str,
) -> Option<String> {
    let mut preds = Vec::new();
    if let Some(feat) = feature {
        preds.push(format!("feature = {feat:?}"));
    }
    if !any_features.is_empty() {
        let joined = any_features
            .iter()
            .map(|f| format!("feature = {f:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        preds.push(format!("any({joined})"));
    }
    if let Some(win_feat) = windows_feature {
        preds.push(format!(
            "any(not(target_os = \"windows\"), feature = {win_feat:?})"
        ));
    }
    match preds.len() {
        0 => None,
        1 => Some(format!("{indent}#[cfg({})]", preds[0])),
        _ => {
            let body = preds
                .into_iter()
                .map(|p| format!("{indent}    {p}"))
                .collect::<Vec<_>>()
                .join(",\n");
            Some(format!("{indent}#[cfg(all(\n{body}\n{indent}))]"))
        }
    }
}

fn lower_all_catalog_shaders(
    wgsl_root: &Path,
    catalog: &ShaderCatalog,
) -> Result<Vec<(CatalogShaderSpec, String, LoweredShader)>, String> {
    let mut specs = catalog.shaders.clone();
    specs.sort_by(|a, b| a.name.cmp(&b.name));
    let mut results = Vec::with_capacity(specs.len());
    for spec in specs {
        let wgsl = assemble_wgsl(wgsl_root, &spec)?;
        let lowered = lower_wgsl_module(&spec.name, &wgsl, &spec.entry_points, &spec.samplers)?;
        results.push((spec, wgsl, lowered));
    }
    Ok(results)
}

/// 生成全部离线 `.dxil` / `.msl` / `.spv` 制品、`manifest.json` 与 `aot_shaders.rs`。
pub fn build() -> Result<(), String> {
    let root = workspace_root()?;
    let catalog = load_catalog(&root)?;
    let wgsl_root = root.join(&catalog.wgsl_root);
    let aot_root = root.join(&catalog.aot_root);
    let rust_module_path = root.join(&catalog.rust_module);

    verify_no_orphaned_wgsl(&wgsl_root, &catalog)?;

    let dxc = find_dxc().ok_or_else(|| {
        "未找到 Windows SDK `dxc.exe`（可安装 Windows 10/11 SDK 或设置 DXC_PATH）".to_owned()
    })?;
    println!("shaders: 使用 DXC {}", dxc.display());

    let lowered_all = lower_all_catalog_shaders(&wgsl_root, &catalog)?;
    let dxil_dir = aot_root.join("dxil");
    let msl_dir = aot_root.join("msl");
    let spv_dir = aot_root.join("spv");
    for dir in [&dxil_dir, &msl_dir, &spv_dir] {
        fs::create_dir_all(dir).map_err(|err| format!("创建目录 {} 失败: {err}", dir.display()))?;
    }

    let tmp = TempDirGuard::new("dxc-build")?;
    let mut expected_files = BTreeSet::new();
    let mut records = Vec::with_capacity(lowered_all.len());

    for (spec, wgsl, lowered) in &lowered_all {
        let wgsl_sha = format_sha256_hex(&compute_sha256(wgsl.as_bytes()));
        let hlsl_lf = normalize_lf(&lowered.hlsl_source);
        let hlsl_sha = format_sha256_hex(&compute_sha256(hlsl_lf.as_bytes()));
        let msl_lf = normalize_lf(&lowered.msl_source);

        let hlsl_tmp_path = tmp.path().join(format!("{}.hlsl", spec.name));
        fs::write(&hlsl_tmp_path, hlsl_lf.as_bytes()).map_err(|err| {
            format!(
                "{}: 写入临时 HLSL {} 失败: {err}",
                spec.name,
                hlsl_tmp_path.display()
            )
        })?;

        let mut dxil_records = Vec::with_capacity(lowered.entry_points.len());
        let mut total_psv = Psv0AuditSummary::default();
        for ep in &lowered.entry_points {
            let rel = format!("dxil/{}.{}.dxil", spec.name, ep.wgsl_entry_file_stem());
            let out_path = aot_root.join(&rel);
            let bytes = compile_hlsl_entry_to_dxil(
                &dxc,
                &spec.name,
                ep.stage,
                &ep.hlsl_name,
                &hlsl_tmp_path,
                &out_path,
            )?;
            let psv = validate_dxil_psv0_samplers(&spec.name, &ep.wgsl_name, &bytes)?;
            total_psv.sampler_heaps += psv.sampler_heaps;
            total_psv.sampler_index_buffers += psv.sampler_index_buffers;
            total_psv.raw_srvs += psv.raw_srvs;
            total_psv.raw_uavs += psv.raw_uavs;
            let sha = format_sha256_hex(&compute_sha256(&bytes));
            let byte_len = u32::try_from(bytes.len())
                .map_err(|_| format!("{}/{}: DXIL 超出 u32 长度", spec.name, ep.wgsl_name))?;
            expected_files.insert(rel.clone());
            dxil_records.push(AotDxilRecord {
                stage: stage_label(ep.stage)?.to_owned(),
                wgsl_entry: ep.wgsl_name.clone(),
                hlsl_entry: ep.hlsl_name.clone(),
                msl_entry: ep.msl_name.clone(),
                path: rel,
                sha256: sha,
                byte_len,
            });
        }
        verify_shader_psv_contract(&spec.name, spec, lowered, total_psv)?;

        let msl_rel = format!("msl/{}.msl", spec.name);
        fs::write(aot_root.join(&msl_rel), msl_lf.as_bytes())
            .map_err(|err| format!("{}: 写入 MSL 失败: {err}", spec.name))?;
        expected_files.insert(msl_rel.clone());
        let msl_rec = AotFileRecord {
            path: msl_rel,
            sha256: format_sha256_hex(&compute_sha256(msl_lf.as_bytes())),
            byte_len: u32::try_from(msl_lf.len())
                .map_err(|_| format!("{}: MSL 超出 u32 长度", spec.name))?,
        };

        let spv_rel = format!("spv/{}.spv", spec.name);
        fs::write(aot_root.join(&spv_rel), &lowered.spirv_bytes)
            .map_err(|err| format!("{}: 写入 SPIR-V 失败: {err}", spec.name))?;
        expected_files.insert(spv_rel.clone());
        let spv_rec = AotFileRecord {
            path: spv_rel,
            sha256: format_sha256_hex(&compute_sha256(&lowered.spirv_bytes)),
            byte_len: u32::try_from(lowered.spirv_bytes.len())
                .map_err(|_| format!("{}: SPIR-V 超出 u32 长度", spec.name))?,
        };

        let bindings_json = AotBindingManifestJson::from(&lowered.binding_manifest);
        let artifact_sha = format_sha256_hex(&compute_shader_artifact_sha256(
            &spec.name,
            &wgsl_sha,
            &hlsl_sha,
            &dxil_records,
            &msl_rec,
            &spv_rec,
            &bindings_json,
        )?);

        records.push(AotShaderRecord {
            name: spec.name.clone(),
            wgsl_sha256: wgsl_sha,
            hlsl_sha256: hlsl_sha,
            artifact_sha256: artifact_sha,
            dxil: dxil_records,
            msl: msl_rec,
            spirv: spv_rec,
            bindings: bindings_json,
        });
    }

    // 清理旧目录残留文件，确保制品树与清单严格 1:1。
    for existing in list_aot_files(&aot_root)? {
        if !expected_files.contains(&existing) {
            let stale_path = aot_root.join(&existing);
            fs::remove_file(&stale_path)
                .map_err(|err| format!("清理过期 AOT 文件 {} 失败: {err}", stale_path.display()))?;
        }
    }

    let bundle_sha = format_sha256_hex(&compute_bundle_sha256(&records));
    let manifest = AotManifestJson {
        schema_version: 1,
        naga_version: NAGA_VERSION.to_owned(),
        hlsl_shader_model: HLSL_SHADER_MODEL.to_owned(),
        msl_version: MSL_VERSION.to_owned(),
        spirv_version: SPIRV_VERSION.to_owned(),
        bundle_sha256: bundle_sha.clone(),
        shaders: records,
    };

    let mut manifest_text = serde_json::to_string_pretty(&manifest)
        .map_err(|err| format!("序列化 manifest.json 失败: {err}"))?;
    manifest_text.push('\n');
    let manifest_path = aot_root.join("manifest.json");
    fs::write(&manifest_path, manifest_text.as_bytes())
        .map_err(|err| format!("写入 {} 失败: {err}", manifest_path.display()))?;

    let rust_src = generate_aot_rust_module(&catalog, &manifest)?;
    fs::write(&rust_module_path, rust_src.as_bytes())
        .map_err(|err| format!("写入 {} 失败: {err}", rust_module_path.display()))?;

    let total_entries: usize = manifest.shaders.iter().map(|s| s.dxil.len()).sum();
    println!(
        "shaders: 已构建 {} 份 AOT 着色器（{} 份 DXIL 入口 + {} 份 MSL + {} 份 SPIR-V），bundle_sha256={bundle_sha}",
        manifest.shaders.len(),
        total_entries,
        manifest.shaders.len(),
        manifest.shaders.len()
    );
    Ok(())
}

/// 全平台只读校验离线着色器包完整性（不写仓库；`verify_dxc` 为 true 时在临时目录复编 DXIL）。
pub fn check(verify_dxc: bool) -> Result<(), String> {
    let root = workspace_root()?;
    let catalog = load_catalog(&root)?;
    let wgsl_root = root.join(&catalog.wgsl_root);
    let aot_root = root.join(&catalog.aot_root);
    let rust_module_path = root.join(&catalog.rust_module);

    verify_no_orphaned_wgsl(&wgsl_root, &catalog)?;

    let manifest_path = aot_root.join("manifest.json");
    let manifest_disk_text = fs::read_to_string(&manifest_path)
        .map_err(|err| format!("读取 {} 失败: {err}", manifest_path.display()))?;
    let manifest: AotManifestJson = serde_json::from_str(&manifest_disk_text)
        .map_err(|err| format!("解析 {} 失败: {err}", manifest_path.display()))?;

    if manifest.schema_version != 1
        || manifest.naga_version != NAGA_VERSION
        || manifest.hlsl_shader_model != HLSL_SHADER_MODEL
        || manifest.msl_version != MSL_VERSION
        || manifest.spirv_version != SPIRV_VERSION
    {
        return Err(format!(
            "manifest.json 版本元数据不匹配（期望 schema=1/naga={NAGA_VERSION}/hlsl={HLSL_SHADER_MODEL}/msl={MSL_VERSION}/spv={SPIRV_VERSION}）"
        ));
    }

    let lowered_all = lower_all_catalog_shaders(&wgsl_root, &catalog)?;
    if manifest.shaders.len() != lowered_all.len() {
        return Err(format!(
            "manifest.json 着色器数 {} 与目录 {} 不一致；请重跑 `cargo run -p xtask --features shaders -- build-shaders`",
            manifest.shaders.len(),
            lowered_all.len()
        ));
    }

    let dxc_opt = if verify_dxc {
        let dxc = find_dxc().ok_or_else(|| {
            "--verify-dxc 需要本机 `dxc.exe`（可安装 Windows SDK 或设置 DXC_PATH）".to_owned()
        })?;
        Some(dxc)
    } else {
        None
    };
    let tmp_guard = if verify_dxc {
        Some(TempDirGuard::new("dxc-verify")?)
    } else {
        None
    };

    let mut expected_files = BTreeSet::new();
    let mut dxil_count = 0usize;

    for ((spec, wgsl, lowered), rec) in lowered_all.iter().zip(manifest.shaders.iter()) {
        if rec.name != spec.name {
            return Err(format!(
                "manifest.json 着色器顺序或名称漂移：期望 `{}`，实际 `{}`",
                spec.name, rec.name
            ));
        }

        let wgsl_sha = format_sha256_hex(&compute_sha256(wgsl.as_bytes()));
        if rec.wgsl_sha256 != wgsl_sha {
            return Err(format!(
                "{}: WGSL 源码已变更（manifest={}，当前={}）；请重跑 `cargo run -p xtask --features shaders -- build-shaders`",
                spec.name, rec.wgsl_sha256, wgsl_sha
            ));
        }

        let hlsl_lf = normalize_lf(&lowered.hlsl_source);
        let hlsl_sha = format_sha256_hex(&compute_sha256(hlsl_lf.as_bytes()));
        if rec.hlsl_sha256 != hlsl_sha {
            return Err(format!(
                "{}: HLSL SM 6.0 输出已漂移（manifest={}，当前={}）；请重跑 `cargo run -p xtask --features shaders -- build-shaders`",
                spec.name, rec.hlsl_sha256, hlsl_sha
            ));
        }

        let expected_bindings = AotBindingManifestJson::from(&lowered.binding_manifest);
        if rec.bindings != expected_bindings {
            return Err(format!(
                "{}: AOT 绑定清单与当前 Naga 下沉结果不一致；请重跑 `cargo run -p xtask --features shaders -- build-shaders`",
                spec.name
            ));
        }
        rec.bindings
            .to_gpu_manifest()
            .validate()
            .map_err(|err| format!("{}: 清单绑定约束校验失败: {err}", spec.name))?;

        // 校验 MSL 文件逐字节一致。
        let expected_msl_rel = format!("msl/{}.msl", spec.name);
        if rec.msl.path != expected_msl_rel {
            return Err(format!("{}: MSL 路径漂移 {}", spec.name, rec.msl.path));
        }
        expected_files.insert(rec.msl.path.clone());
        let msl_lf = normalize_lf(&lowered.msl_source);
        let msl_disk = fs::read_to_string(aot_root.join(&rec.msl.path))
            .map_err(|err| format!("{}: 读取 {} 失败: {err}", spec.name, rec.msl.path))?;
        if normalize_lf(&msl_disk) != msl_lf {
            return Err(format!(
                "{}: 磁盘 MSL 制品 {} 与当前 Naga 输出不一致",
                spec.name, rec.msl.path
            ));
        }
        let msl_sha = format_sha256_hex(&compute_sha256(msl_lf.as_bytes()));
        if rec.msl.sha256 != msl_sha || rec.msl.byte_len as usize != msl_lf.len() {
            return Err(format!("{}: manifest.json MSL 摘要或长度不匹配", spec.name));
        }

        // 校验 SPIR-V 文件逐字节一致。
        let expected_spv_rel = format!("spv/{}.spv", spec.name);
        if rec.spirv.path != expected_spv_rel {
            return Err(format!("{}: SPIR-V 路径漂移 {}", spec.name, rec.spirv.path));
        }
        expected_files.insert(rec.spirv.path.clone());
        let spv_disk = fs::read(aot_root.join(&rec.spirv.path))
            .map_err(|err| format!("{}: 读取 {} 失败: {err}", spec.name, rec.spirv.path))?;
        if spv_disk != lowered.spirv_bytes {
            return Err(format!(
                "{}: 磁盘 SPIR-V 制品 {} 与当前 Naga 输出不一致",
                spec.name, rec.spirv.path
            ));
        }
        let spv_sha = format_sha256_hex(&compute_sha256(&spv_disk));
        if rec.spirv.sha256 != spv_sha || rec.spirv.byte_len as usize != spv_disk.len() {
            return Err(format!(
                "{}: manifest.json SPIR-V 摘要或长度不匹配",
                spec.name
            ));
        }

        // 校验每个 DXIL 入口的容器、零售校验和、PSV0 采样器约束与 SHA-256。
        if rec.dxil.len() != lowered.entry_points.len() {
            return Err(format!(
                "{}: DXIL 入口数 {} 与 WGSL 入口数 {} 不一致",
                spec.name,
                rec.dxil.len(),
                lowered.entry_points.len()
            ));
        }

        let hlsl_tmp_path = if let Some(tmp) = &tmp_guard {
            let p = tmp.path().join(format!("{}.hlsl", spec.name));
            fs::write(&p, hlsl_lf.as_bytes())
                .map_err(|err| format!("{}: 写入临时 HLSL 失败: {err}", spec.name))?;
            Some(p)
        } else {
            None
        };

        let mut total_psv = Psv0AuditSummary::default();
        let mut rebuilt_psv = Psv0AuditSummary::default();
        for (d_rec, ep) in rec.dxil.iter().zip(lowered.entry_points.iter()) {
            let expected_stage = stage_label(ep.stage)?;
            let expected_rel = format!("dxil/{}.{}.dxil", spec.name, ep.wgsl_entry_file_stem());
            if d_rec.stage != expected_stage
                || d_rec.wgsl_entry != ep.wgsl_name
                || d_rec.hlsl_entry != ep.hlsl_name
                || d_rec.msl_entry != ep.msl_name
                || d_rec.path != expected_rel
            {
                return Err(format!(
                    "{}/{}: manifest.json DXIL 入口元数据不匹配",
                    spec.name, ep.wgsl_name
                ));
            }
            expected_files.insert(d_rec.path.clone());
            let dxil_disk = fs::read(aot_root.join(&d_rec.path))
                .map_err(|err| format!("{}: 读取 {} 失败: {err}", spec.name, d_rec.path))?;
            validate_dxbc_container(&dxil_disk).map_err(|err| {
                format!(
                    "{}: {} DXBC 零售校验和验证失败: {err}",
                    spec.name, d_rec.path
                )
            })?;
            let psv = validate_dxil_psv0_samplers(&spec.name, &ep.wgsl_name, &dxil_disk)?;
            total_psv.sampler_heaps += psv.sampler_heaps;
            total_psv.sampler_index_buffers += psv.sampler_index_buffers;
            total_psv.raw_srvs += psv.raw_srvs;
            total_psv.raw_uavs += psv.raw_uavs;
            let dxil_sha = format_sha256_hex(&compute_sha256(&dxil_disk));
            if d_rec.sha256 != dxil_sha || d_rec.byte_len as usize != dxil_disk.len() {
                return Err(format!(
                    "{}: {} 的 SHA-256 或长度与 manifest.json 不匹配",
                    spec.name, d_rec.path
                ));
            }

            if let (Some(dxc), Some(tmp), Some(hlsl_path)) = (&dxc_opt, &tmp_guard, &hlsl_tmp_path)
            {
                let verify_out =
                    tmp.path()
                        .join(format!("{}.{}.dxil", spec.name, ep.wgsl_entry_file_stem()));
                let rebuilt = compile_hlsl_entry_to_dxil(
                    dxc,
                    &spec.name,
                    ep.stage,
                    &ep.hlsl_name,
                    hlsl_path,
                    &verify_out,
                )?;
                let r_psv = validate_dxil_psv0_samplers(&spec.name, &ep.wgsl_name, &rebuilt)?;
                rebuilt_psv.sampler_heaps += r_psv.sampler_heaps;
                rebuilt_psv.sampler_index_buffers += r_psv.sampler_index_buffers;
                rebuilt_psv.raw_srvs += r_psv.raw_srvs;
                rebuilt_psv.raw_uavs += r_psv.raw_uavs;
            }
            dxil_count += 1;
        }
        verify_shader_psv_contract(&spec.name, spec, lowered, total_psv)?;
        if verify_dxc {
            verify_shader_psv_contract(&spec.name, spec, lowered, rebuilt_psv)?;
        }

        let expected_art_sha = format_sha256_hex(&compute_shader_artifact_sha256(
            &spec.name,
            &rec.wgsl_sha256,
            &rec.hlsl_sha256,
            &rec.dxil,
            &rec.msl,
            &rec.spirv,
            &rec.bindings,
        )?);
        if rec.artifact_sha256 != expected_art_sha {
            return Err(format!(
                "{}: artifact_sha256 校验失败（manifest={}，计算={}）",
                spec.name, rec.artifact_sha256, expected_art_sha
            ));
        }
    }

    let expected_bundle_sha = format_sha256_hex(&compute_bundle_sha256(&manifest.shaders));
    if manifest.bundle_sha256 != expected_bundle_sha {
        return Err(format!(
            "manifest.json bundle_sha256 校验失败（manifest={}，计算={}）",
            manifest.bundle_sha256, expected_bundle_sha
        ));
    }

    let mut expected_manifest_text = serde_json::to_string_pretty(&manifest)
        .map_err(|err| format!("序列化 manifest.json 失败: {err}"))?;
    expected_manifest_text.push('\n');
    if normalize_lf(&manifest_disk_text) != expected_manifest_text {
        return Err(
            "manifest.json 格式漂移；请重跑 `cargo run -p xtask --features shaders -- build-shaders`"
                .to_owned(),
        );
    }

    let actual_files = list_aot_files(&aot_root)?;
    let stale: Vec<String> = actual_files.difference(&expected_files).cloned().collect();
    if !stale.is_empty() {
        return Err(format!(
            "检测到未在 manifest.json 登记的残留 AOT 文件: {}",
            stale.join(", ")
        ));
    }

    let expected_rust = generate_aot_rust_module(&catalog, &manifest)?;
    let disk_rust = fs::read_to_string(&rust_module_path)
        .map_err(|err| format!("读取 {} 失败: {err}", rust_module_path.display()))?;
    if normalize_lf(&disk_rust) != expected_rust {
        return Err(format!(
            "{} 与清单生成结果不一致；请重跑 `cargo run -p xtask --features shaders -- build-shaders`",
            catalog.rust_module
        ));
    }

    println!(
        "shaders: 校验通过（{} 份着色器、{} 份 DXIL 零售签名与 PSV0 验证通过、{} 份 MSL、{} 份 SPIR-V{}，bundle_sha256={}）",
        manifest.shaders.len(),
        dxil_count,
        manifest.shaders.len(),
        manifest.shaders.len(),
        if verify_dxc {
            "、DXC 复编通过"
        } else {
            ""
        },
        manifest.bundle_sha256
    );
    Ok(())
}

trait EntryFileStem {
    fn wgsl_entry_file_stem(&self) -> &str;
}

impl EntryFileStem for crate::shaders_compile::CompiledEntryPoint {
    fn wgsl_entry_file_stem(&self) -> &str {
        &self.wgsl_name
    }
}

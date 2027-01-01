//! 离线 AOT 着色器目录/清单结构与 `aot_shaders.rs` 确定性模块生成器（零 `naga` 依赖）。
//!
//! 同时服务两处单一真源消费者：
//! - `xtask check-architecture`（默认无 `shaders` feature）：直接基于 `shader_catalog.json` 与
//!   `manifest.json` 逐字节核对 `crates/render/src/gpu/aot_shaders.rs`，守住 `GENERATED_FILES` 白名单；
//! - `xtask --features shaders build-shaders` / `check-shaders`：完整 WGSL → DXIL/MSL/SPIR-V 编译与校验。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use zenui_gpu::parse_sha256_hex;
#[cfg(feature = "shaders")]
use zenui_gpu::{
    AotBindingManifest, HlslAotBindingMap, HlslBindingTarget, HlslSamplerBindingTarget,
    MslAotEntryPointMap, MslBindingTarget, SpirvAotBindingMap, SpirvBindingTarget,
};

pub const CATALOG_REL_PATH: &str = "crates/render/shaders/shader_catalog.json";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogEntryPoint {
    pub stage: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogSamplerSpec {
    pub group: u32,
    pub binding: u32,
    pub heap_slot: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CatalogShaderSpec {
    pub name: String,
    #[serde(default)]
    pub feature: Option<String>,
    #[serde(default)]
    pub any_features: Vec<String>,
    #[serde(default)]
    pub windows_feature: Option<String>,
    #[serde(default)]
    pub preamble: Option<String>,
    pub parts: Vec<String>,
    pub entry_points: Vec<CatalogEntryPoint>,
    #[cfg_attr(not(feature = "shaders"), allow(dead_code))]
    #[serde(default)]
    pub samplers: Vec<CatalogSamplerSpec>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ShaderCatalog {
    pub schema_version: u32,
    #[cfg_attr(not(feature = "shaders"), allow(dead_code))]
    pub wgsl_root: String,
    pub aot_root: String,
    pub rust_module: String,
    pub shaders: Vec<CatalogShaderSpec>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AotManifestJson {
    pub schema_version: u32,
    pub naga_version: String,
    pub hlsl_shader_model: String,
    pub msl_version: String,
    pub spirv_version: String,
    pub bundle_sha256: String,
    pub shaders: Vec<AotShaderRecord>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AotShaderRecord {
    pub name: String,
    pub wgsl_sha256: String,
    pub hlsl_sha256: String,
    pub artifact_sha256: String,
    pub dxil: Vec<AotDxilRecord>,
    pub msl: AotFileRecord,
    pub spirv: AotFileRecord,
    pub bindings: AotBindingManifestJson,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AotDxilRecord {
    pub stage: String,
    pub wgsl_entry: String,
    pub hlsl_entry: String,
    pub msl_entry: String,
    pub path: String,
    pub sha256: String,
    pub byte_len: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AotFileRecord {
    pub path: String,
    pub sha256: String,
    pub byte_len: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AotBindingManifestJson {
    pub hlsl: HlslAotBindingMapJson,
    pub msl_entries: Vec<MslAotEntryPointMapJson>,
    pub spirv: SpirvAotBindingMapJson,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct HlslAotBindingMapJson {
    pub bindings: Vec<HlslBindingTargetJson>,
    pub samplers: Vec<HlslSamplerBindingTargetJson>,
    pub immediates_target: Option<(u8, u32)>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct HlslBindingTargetJson {
    pub group: u32,
    pub binding: u32,
    pub space: u8,
    pub register: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct HlslSamplerBindingTargetJson {
    pub group: u32,
    pub binding: u32,
    pub index_buffer_space: u8,
    pub index_buffer_register: u32,
    pub heap_slot: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MslAotEntryPointMapJson {
    pub entry_point: String,
    pub resources: Vec<MslBindingTargetJson>,
    pub sizes_buffer_slot: Option<u8>,
    pub dummy_sizes_buffer_min_bytes: u32,
    pub immediates_buffer_slot: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MslBindingTargetJson {
    pub group: u32,
    pub binding: u32,
    pub buffer_slot: Option<u8>,
    pub texture_slot: Option<u8>,
    pub sampler_slot: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SpirvAotBindingMapJson {
    pub bindings: Vec<SpirvBindingTargetJson>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SpirvBindingTargetJson {
    pub group: u32,
    pub binding: u32,
}

#[cfg(feature = "shaders")]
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

#[cfg(feature = "shaders")]
impl AotBindingManifestJson {
    pub fn to_gpu_manifest(&self) -> AotBindingManifest {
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

pub fn load_catalog(root: &Path) -> Result<ShaderCatalog, String> {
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
            return Err(format!("非法着色器名 `{}`", spec.name));
        }
        if !names.insert(spec.name.clone()) {
            return Err(format!(
                "shader_catalog.json 存在重复着色器 `{}`",
                spec.name
            ));
        }
        if spec.parts.is_empty() {
            return Err(format!("着色器 `{}` 缺少 parts 源码列表", spec.name));
        }
        if spec.entry_points.is_empty() {
            return Err(format!("着色器 `{}` 缺少 entry_points", spec.name));
        }
    }
    Ok(catalog)
}

pub fn load_manifest(root: &Path, catalog: &ShaderCatalog) -> Result<AotManifestJson, String> {
    let path = root.join(&catalog.aot_root).join("manifest.json");
    let text = fs::read_to_string(&path)
        .map_err(|err| format!("读取着色器清单 {} 失败: {err}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|err| format!("解析着色器清单 {} 失败: {err}", path.display()))
}

fn format_sha_expr(hex: &str) -> Result<String, String> {
    if parse_sha256_hex(hex).is_none() || hex.len() != 64 {
        return Err(format!("非法 SHA-256 十六进制摘要 `{hex}`"));
    }
    Ok(format!("sha(b\"{hex}\")"))
}

pub fn generate_aot_rust_module(
    catalog: &ShaderCatalog,
    manifest: &AotManifestJson,
) -> Result<String, String> {
    let spec_by_name: BTreeMap<&str, &CatalogShaderSpec> = catalog
        .shaders
        .iter()
        .map(|s| (s.name.as_str(), s))
        .collect();
    let bundle_expr = format_sha_expr(&manifest.bundle_sha256)?;

    let mut out = String::new();
    out.push_str(
        "// @generated by xtask (--features shaders build-shaders). Do not edit manually.\n",
    );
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

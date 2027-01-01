//! 离线多后端 AOT 着色器编译核心（`WGSL -> naga 30.0.2 -> HLSL SM 6.0 / DXC DXIL + MSL >= 1.2 + SPIR-V 1.3`）。
//!
//! 强制守住 ADR-0095 全部硬 ABI 约束：
//! - 三后端一律开启 `fake_missing_bindings: false`；
//! - IR 校验严格拒绝 `arrayLength()` 与比较采样器（`TypeInner::Sampler { comparison: true }`）；
//! - HLSL 固定 `ShaderModel::V6_0`、`restrict_indexing: false`、显式 `binding_map` /
//!   `sampler_heap_target`（`s0, space0`）/ `sampler_buffer_binding_map`（`space8`），
//!   并经 Windows SDK `dxc.exe`（严禁 `-keep-all-resources`）生成真实签名 `.dxil` 后由
//!   [`zenui_gpu::validate_dxbc_container`] 复算零售校验和并拒收 `BYPASS`/`PREVIEW_BYPASS`；
//! - MSL 固定 `lang_version: (2, 3)`（`>= (1, 2)`）、`BoundsCheckPolicy::Unchecked`、完整
//!   `per_entry_point_map[ep].resources` 与 `sizes_buffer: Some(30)`（避开 `0..20` 资源槽与 `20..30` 顶点槽）；
//! - SPIR-V 固定 `1.3`、`BoundsCheckPolicy::Unchecked` 与显式恒等 `binding_map`。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use naga::back::{hlsl, msl, spv};
use naga::proc::{BoundsCheckPolicies, BoundsCheckPolicy};
use naga::valid::{Capabilities, ValidationFlags, Validator};
use naga::{
    AddressSpace, ArraySize, Expression, Function, Handle, Module, ShaderStage, Type, TypeInner,
};
use serde::{Deserialize, Serialize};
use zenui_gpu::{
    AotBindingManifest, HLSL_SAMPLER_INDEX_BUFFER_SPACE, HlslAotBindingMap, HlslBindingTarget,
    HlslSamplerBindingTarget, MslAotEntryPointMap, MslBindingTarget, NAGA_SAMPLER_HEAP_CAPACITY,
    RESERVED_MSL_SIZES_BUFFER_SLOT, RESERVED_MSL_VERTEX_BUFFER_BASE, SpirvAotBindingMap,
    SpirvBindingTarget, validate_dxbc_container,
};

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
    #[serde(default)]
    pub samplers: Vec<CatalogSamplerSpec>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ShaderCatalog {
    pub schema_version: u32,
    pub wgsl_root: String,
    pub aot_root: String,
    pub rust_module: String,
    pub shaders: Vec<CatalogShaderSpec>,
}

#[derive(Clone, Debug)]
pub struct CompiledEntryPoint {
    pub stage: ShaderStage,
    pub wgsl_name: String,
    pub hlsl_name: String,
    pub msl_name: String,
}

#[derive(Clone, Debug)]
pub struct LoweredShader {
    pub hlsl_source: String,
    pub msl_source: String,
    pub spirv_bytes: Vec<u8>,
    pub entry_points: Vec<CompiledEntryPoint>,
    pub binding_manifest: AotBindingManifest,
}

/// 将单份完整 WGSL 源码经 `naga 30.0.2` 下沉至 HLSL SM 6.0、MSL 2.3 与 SPIR-V 1.3，
/// 同时强制执行全部 IR 与三后端绑定完备性不变式。
pub fn lower_wgsl_module(
    shader_name: &str,
    wgsl_source: &str,
    expected_entries: &[CatalogEntryPoint],
    sampler_specs: &[CatalogSamplerSpec],
) -> Result<LoweredShader, String> {
    let module = naga::front::wgsl::parse_str(wgsl_source).map_err(|err| {
        format!(
            "{shader_name}: WGSL 解析失败:\n{}",
            err.emit_to_string(wgsl_source)
        )
    })?;

    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::DUAL_SOURCE_BLENDING);
    let info = validator
        .validate(&module)
        .map_err(|err| format!("{shader_name}: Naga IR 校验失败: {err}"))?;

    audit_naga_ir(shader_name, &module, expected_entries)?;

    let (hlsl_source, hlsl_entry_names, hlsl_map) =
        lower_to_hlsl(shader_name, &module, &info, sampler_specs)?;
    let (msl_source, msl_entry_names, msl_entries) = lower_to_msl(shader_name, &module, &info)?;
    let (spirv_bytes, spirv_map) = lower_to_spirv(shader_name, &module, &info)?;

    let binding_manifest = AotBindingManifest {
        hlsl: hlsl_map,
        msl_entries,
        spirv: spirv_map,
    };
    binding_manifest
        .validate()
        .map_err(|err| format!("{shader_name}: AOT 绑定清单校验失败: {err}"))?;

    let mut entry_points = Vec::with_capacity(module.entry_points.len());
    for (idx, ep) in module.entry_points.iter().enumerate() {
        entry_points.push(CompiledEntryPoint {
            stage: ep.stage,
            wgsl_name: ep.name.clone(),
            hlsl_name: hlsl_entry_names[idx].clone(),
            msl_name: msl_entry_names[idx].clone(),
        });
    }

    Ok(LoweredShader {
        hlsl_source,
        msl_source,
        spirv_bytes,
        entry_points,
        binding_manifest,
    })
}

fn parse_stage(stage: &str) -> Result<ShaderStage, String> {
    match stage {
        "vertex" => Ok(ShaderStage::Vertex),
        "fragment" => Ok(ShaderStage::Fragment),
        "compute" => Ok(ShaderStage::Compute),
        other => Err(format!("未知着色器阶段 `{other}`")),
    }
}

pub fn stage_to_dxc_profile(stage: ShaderStage) -> Result<&'static str, String> {
    match stage {
        ShaderStage::Vertex => Ok("vs_6_0"),
        ShaderStage::Fragment => Ok("ps_6_0"),
        ShaderStage::Compute => Ok("cs_6_0"),
        other => Err(format!("不支持的 DXIL 阶段 {other:?}")),
    }
}

pub fn stage_tag(stage: ShaderStage) -> &'static str {
    match stage {
        ShaderStage::Vertex => "vs",
        ShaderStage::Fragment => "ps",
        ShaderStage::Compute => "cs",
        _ => "other",
    }
}

/// 强制校验 IR 不变量：零 `arrayLength()`、零比较采样器、入口点与目录 1:1 匹配。
fn audit_naga_ir(
    shader_name: &str,
    module: &Module,
    expected_entries: &[CatalogEntryPoint],
) -> Result<(), String> {
    for (_, ty) in module.types.iter() {
        if matches!(ty.inner, TypeInner::Sampler { comparison: true }) {
            return Err(format!(
                "{shader_name}: 禁止使用比较采样器（sampler_comparison）；HLSL 采样器堆仅启用标准采样器"
            ));
        }
    }

    let check_fn = |label: &str, func: &Function| -> Result<(), String> {
        for (_, expr) in func.expressions.iter() {
            if matches!(expr, Expression::ArrayLength(_)) {
                return Err(format!(
                    "{shader_name}: 函数 `{label}` 出现被禁用的 `arrayLength()` 调用；三后端只读存储缓冲严禁依赖运行期长度查询"
                ));
            }
        }
        Ok(())
    };
    for (_, func) in module.functions.iter() {
        let label = func.name.as_deref().unwrap_or("<anonymous>");
        check_fn(label, func)?;
    }
    for ep in &module.entry_points {
        check_fn(&ep.name, &ep.function)?;
    }

    let mut actual_set = BTreeSet::new();
    for ep in &module.entry_points {
        actual_set.insert((stage_tag(ep.stage), ep.name.as_str()));
    }
    let mut expected_set = BTreeSet::new();
    for spec in expected_entries {
        let stage = parse_stage(&spec.stage)?;
        if !expected_set.insert((stage_tag(stage), spec.name.as_str())) {
            return Err(format!(
                "{shader_name}: shader_catalog.json 重复声明入口点 ({}, {})",
                spec.stage, spec.name
            ));
        }
    }
    if actual_set != expected_set {
        return Err(format!(
            "{shader_name}: 入口点集合不匹配：清单声明 {expected_set:?}，WGSL 实际为 {actual_set:?}"
        ));
    }

    Ok(())
}

fn lower_to_hlsl(
    shader_name: &str,
    module: &Module,
    info: &naga::valid::ModuleInfo,
    sampler_specs: &[CatalogSamplerSpec],
) -> Result<(String, Vec<String>, HlslAotBindingMap), String> {
    let mut sampler_lookup: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for s in sampler_specs {
        if s.heap_slot >= NAGA_SAMPLER_HEAP_CAPACITY {
            return Err(format!(
                "{shader_name}: 采样器 ({}, {}) 堆槽 {} 超出上限 {NAGA_SAMPLER_HEAP_CAPACITY}",
                s.group, s.binding, s.heap_slot
            ));
        }
        if sampler_lookup
            .insert((s.group, s.binding), s.heap_slot)
            .is_some()
        {
            return Err(format!(
                "{shader_name}: 重复声明采样器 ({}, {})",
                s.group, s.binding
            ));
        }
    }

    let mut binding_map = hlsl::BindingMap::new();
    let mut sampler_groups = BTreeSet::new();
    let mut seen_samplers = BTreeSet::new();
    let mut manifest_bindings = Vec::new();
    let mut manifest_samplers = Vec::new();

    for (_, gv) in module.global_variables.iter() {
        let Some(rb) = gv.binding else {
            continue;
        };
        let is_sampler = matches!(module.types[gv.ty].inner, TypeInner::Sampler { .. });
        let space = u8::try_from(rb.group).map_err(|_| {
            format!(
                "{shader_name}: @group({}) 超出 HLSL u8 register space 范围",
                rb.group
            )
        })?;
        if space == HLSL_SAMPLER_INDEX_BUFFER_SPACE {
            return Err(format!(
                "{shader_name}: @group({space}) 与 HLSL 采样器索引缓冲保留空间 space{HLSL_SAMPLER_INDEX_BUFFER_SPACE} 冲突"
            ));
        }

        if is_sampler {
            let Some(&heap_slot) = sampler_lookup.get(&(rb.group, rb.binding)) else {
                return Err(format!(
                    "{shader_name}: WGSL 采样器 @group({}) @binding({}) 未在 shader_catalog.json 登记采样器堆槽",
                    rb.group, rb.binding
                ));
            };
            seen_samplers.insert((rb.group, rb.binding));
            sampler_groups.insert(rb.group);
            binding_map.insert(
                rb,
                hlsl::BindTarget {
                    space,
                    register: heap_slot,
                    binding_array_size: None,
                    dynamic_storage_buffer_offsets_index: None,
                    restrict_indexing: false,
                },
            );
            manifest_samplers.push(HlslSamplerBindingTarget {
                group: rb.group,
                binding: rb.binding,
                index_buffer_space: HLSL_SAMPLER_INDEX_BUFFER_SPACE,
                index_buffer_register: rb.group,
                heap_slot,
            });
        } else {
            binding_map.insert(
                rb,
                hlsl::BindTarget {
                    space,
                    register: rb.binding,
                    binding_array_size: None,
                    dynamic_storage_buffer_offsets_index: None,
                    restrict_indexing: false,
                },
            );
            manifest_bindings.push(HlslBindingTarget {
                group: rb.group,
                binding: rb.binding,
                space,
                register: rb.binding,
            });
        }
    }

    for &(g, b) in sampler_lookup.keys() {
        if !seen_samplers.contains(&(g, b)) {
            return Err(format!(
                "{shader_name}: shader_catalog.json 声明了多余采样器 ({g}, {b})，WGSL 中不存在对应变量"
            ));
        }
    }

    let mut sampler_buffer_binding_map = hlsl::SamplerIndexBufferBindingMap::new();
    for group in sampler_groups {
        sampler_buffer_binding_map.insert(
            hlsl::SamplerIndexBufferKey { group },
            hlsl::BindTarget {
                space: HLSL_SAMPLER_INDEX_BUFFER_SPACE,
                register: group,
                binding_array_size: None,
                dynamic_storage_buffer_offsets_index: None,
                restrict_indexing: false,
            },
        );
    }

    let opts = hlsl::Options {
        shader_model: hlsl::ShaderModel::V6_0,
        binding_map,
        fake_missing_bindings: false,
        special_constants_binding: None,
        immediates_target: None,
        sampler_heap_target: hlsl::SamplerHeapBindTargets {
            standard_samplers: hlsl::BindTarget {
                space: 0,
                register: 0,
                binding_array_size: None,
                dynamic_storage_buffer_offsets_index: None,
                restrict_indexing: false,
            },
            comparison_samplers: hlsl::BindTarget {
                space: 1,
                register: 0,
                binding_array_size: None,
                dynamic_storage_buffer_offsets_index: None,
                restrict_indexing: false,
            },
        },
        sampler_buffer_binding_map,
        dynamic_storage_buffer_offsets_targets: BTreeMap::new(),
        external_texture_binding_map: BTreeMap::new(),
        zero_initialize_workgroup_memory: false,
        restrict_indexing: false,
        force_loop_bounding: false,
        task_dispatch_limits: None,
        mesh_shader_primitive_indices_clamp: false,
        ray_query_initialization_tracking: false,
    };

    let mut hlsl_out = String::new();
    let pipe_opts = hlsl::PipelineOptions::default();
    let mut writer = hlsl::Writer::new(&mut hlsl_out, &opts, &pipe_opts);
    let reflection = writer
        .write(module, info, None)
        .map_err(|err| format!("{shader_name}: HLSL SM 6.0 生成失败: {err}"))?;

    // Naga 30.0.2 会在任何使用采样器的模块顶部统一声明 `nagaComparisonSamplerHeap[2048]`；
    // 严禁在着色器体中索引该堆（且 DXC 编译时不传 `-keep-all-resources` 会将该未用声明彻底剔除）。
    for line in hlsl_out.lines() {
        if line.contains("nagaComparisonSamplerHeap")
            && !line
                .trim_start()
                .starts_with("SamplerComparisonState nagaComparisonSamplerHeap[2048]: register(")
        {
            return Err(format!(
                "{shader_name}: 生成的 HLSL 引用了被禁用的 `nagaComparisonSamplerHeap`: `{line}`"
            ));
        }
    }

    let mut entry_names = Vec::with_capacity(reflection.entry_point_names.len());
    for (idx, res) in reflection.entry_point_names.into_iter().enumerate() {
        let name = res.map_err(|err| {
            format!("{shader_name}: HLSL 入口 #{idx} 存在缺失绑定或转译失败: {err}")
        })?;
        entry_names.push(name);
    }

    manifest_bindings.sort_by_key(|b| (b.group, b.binding));
    manifest_samplers.sort_by_key(|s| (s.group, s.binding));

    Ok((
        hlsl_out,
        entry_names,
        HlslAotBindingMap {
            bindings: manifest_bindings,
            samplers: manifest_samplers,
            immediates_target: None,
        },
    ))
}

fn type_needs_host_buffer_byte_size(module: &Module, ty: Handle<Type>) -> bool {
    match &module.types[ty].inner {
        TypeInner::Array {
            size: ArraySize::Dynamic,
            ..
        } => true,
        TypeInner::Struct { members, .. } => members
            .iter()
            .any(|m| type_needs_host_buffer_byte_size(module, m.ty)),
        _ => false,
    }
}

fn lower_to_msl(
    shader_name: &str,
    module: &Module,
    info: &naga::valid::ModuleInfo,
) -> Result<(String, Vec<String>, Vec<MslAotEntryPointMap>), String> {
    let mut bound_globals: Vec<(
        Handle<naga::GlobalVariable>,
        naga::ResourceBinding,
        AddressSpace,
        Handle<Type>,
    )> = module
        .global_variables
        .iter()
        .filter_map(|(handle, gv)| gv.binding.map(|rb| (handle, rb, gv.space, gv.ty)))
        .collect();
    bound_globals.sort_by_key(|(_, rb, _, _)| (rb.group, rb.binding));

    // `struct _mslBufferSizes` 按整个模块内所有需要宿主机字节长度的全局变量生成 `uint` 字段。
    let module_dynamic_global_count = module
        .global_variables
        .iter()
        .filter(|(_, gv)| {
            matches!(gv.space, AddressSpace::Storage { .. })
                && type_needs_host_buffer_byte_size(module, gv.ty)
        })
        .count();

    let mut per_entry_point_map = msl::EntryPointResourceMap::new();
    let mut manifest_entries = Vec::with_capacity(module.entry_points.len());

    for (ep_idx, ep) in module.entry_points.iter().enumerate() {
        let ep_info = info.get_entry_point(ep_idx);
        let mut resources = msl::BindingMap::new();
        let mut manifest_res = Vec::new();
        let mut next_buf: u8 = 0;
        let mut next_tex: u8 = 0;
        let mut next_samp: u8 = 0;

        for &(_, rb, space, ty) in &bound_globals {
            let (target, m_target) = match &module.types[ty].inner {
                TypeInner::Image { .. } => {
                    let slot = next_tex;
                    next_tex = next_tex
                        .checked_add(1)
                        .ok_or_else(|| format!("{shader_name}: MSL texture 槽位溢出"))?;
                    (
                        msl::BindTarget {
                            texture: Some(slot),
                            ..Default::default()
                        },
                        MslBindingTarget {
                            group: rb.group,
                            binding: rb.binding,
                            buffer_slot: None,
                            texture_slot: Some(slot),
                            sampler_slot: None,
                        },
                    )
                }
                TypeInner::Sampler { .. } => {
                    let slot = next_samp;
                    next_samp = next_samp
                        .checked_add(1)
                        .ok_or_else(|| format!("{shader_name}: MSL sampler 槽位溢出"))?;
                    (
                        msl::BindTarget {
                            sampler: Some(msl::BindSamplerTarget::Resource(slot)),
                            ..Default::default()
                        },
                        MslBindingTarget {
                            group: rb.group,
                            binding: rb.binding,
                            buffer_slot: None,
                            texture_slot: None,
                            sampler_slot: Some(slot),
                        },
                    )
                }
                _ => {
                    let slot = next_buf;
                    if u32::from(slot) >= RESERVED_MSL_VERTEX_BUFFER_BASE
                        || u32::from(slot) == RESERVED_MSL_SIZES_BUFFER_SLOT
                    {
                        return Err(format!(
                            "{shader_name}: MSL buffer 槽位 {slot} 与顶点/sizes 保留槽冲突"
                        ));
                    }
                    next_buf += 1;
                    let mutable = matches!(
                        space,
                        AddressSpace::Storage { access } if access.contains(naga::StorageAccess::STORE)
                    );
                    (
                        msl::BindTarget {
                            buffer: Some(slot),
                            mutable,
                            ..Default::default()
                        },
                        MslBindingTarget {
                            group: rb.group,
                            binding: rb.binding,
                            buffer_slot: Some(slot),
                            texture_slot: None,
                            sampler_slot: None,
                        },
                    )
                }
            };
            resources.insert(rb, target);
            manifest_res.push(m_target);
        }

        let ep_needs_sizes = bound_globals.iter().any(|&(handle, _, space, ty)| {
            !ep_info[handle].is_empty()
                && matches!(space, AddressSpace::Storage { .. })
                && type_needs_host_buffer_byte_size(module, ty)
        });
        let sizes_buffer = ep_needs_sizes.then_some(RESERVED_MSL_SIZES_BUFFER_SLOT as u8);
        let dummy_min_bytes = if ep_needs_sizes {
            ((module_dynamic_global_count as u32) * 4).max(64)
        } else {
            0
        };

        per_entry_point_map.insert(
            ep.name.clone(),
            msl::EntryPointResources {
                resources,
                immediates_buffer: None,
                sizes_buffer,
            },
        );
        manifest_entries.push(MslAotEntryPointMap {
            entry_point: ep.name.clone(),
            resources: manifest_res,
            sizes_buffer_slot: sizes_buffer,
            dummy_sizes_buffer_min_bytes: dummy_min_bytes,
            immediates_buffer_slot: None,
        });
    }

    let opts = msl::Options {
        lang_version: (2, 3),
        per_entry_point_map,
        inline_samplers: Vec::new(),
        spirv_cross_compatibility: false,
        fake_missing_bindings: false,
        bounds_check_policies: BoundsCheckPolicies {
            index: BoundsCheckPolicy::Unchecked,
            buffer: BoundsCheckPolicy::Unchecked,
            image_load: BoundsCheckPolicy::Unchecked,
            binding_array: BoundsCheckPolicy::Unchecked,
        },
        zero_initialize_workgroup_memory: false,
        force_loop_bounding: false,
        task_dispatch_limits: None,
        mesh_shader_primitive_indices_clamp: false,
        emit_int_div_checks: false,
        ray_query_initialization_tracking: false,
    };
    let pipe_opts = msl::PipelineOptions {
        entry_point: None,
        allow_and_force_point_size: false,
        vertex_pulling_transform: false,
        vertex_buffer_mappings: Vec::new(),
        ..Default::default()
    };

    let (msl_source, translation_info) = msl::write_string(module, info, &opts, &pipe_opts)
        .map_err(|err| format!("{shader_name}: MSL 2.3 生成失败: {err}"))?;

    let mut entry_names = Vec::with_capacity(translation_info.entry_point_names.len());
    for (idx, res) in translation_info.entry_point_names.into_iter().enumerate() {
        let name = res.map_err(|err| {
            format!("{shader_name}: MSL 入口 #{idx} 存在缺失绑定或转译失败: {err}")
        })?;
        entry_names.push(name);
    }

    Ok((msl_source, entry_names, manifest_entries))
}

fn lower_to_spirv(
    shader_name: &str,
    module: &Module,
    info: &naga::valid::ModuleInfo,
) -> Result<(Vec<u8>, SpirvAotBindingMap), String> {
    let mut binding_map = spv::BindingMap::new();
    let mut manifest_bindings = Vec::new();
    for (_, gv) in module.global_variables.iter() {
        let Some(rb) = gv.binding else {
            continue;
        };
        binding_map.insert(
            rb,
            spv::BindingInfo {
                descriptor_set: rb.group,
                binding: rb.binding,
                binding_array_size: None,
            },
        );
        manifest_bindings.push(SpirvBindingTarget {
            group: rb.group,
            binding: rb.binding,
        });
    }
    manifest_bindings.sort_by_key(|b| (b.group, b.binding));

    let opts = spv::Options {
        lang_version: (1, 3),
        flags: spv::WriterFlags::ADJUST_COORDINATE_SPACE | spv::WriterFlags::CLAMP_FRAG_DEPTH,
        fake_missing_bindings: false,
        binding_map,
        capabilities: None,
        bounds_check_policies: BoundsCheckPolicies {
            index: BoundsCheckPolicy::Unchecked,
            buffer: BoundsCheckPolicy::Unchecked,
            image_load: BoundsCheckPolicy::Unchecked,
            binding_array: BoundsCheckPolicy::Unchecked,
        },
        zero_initialize_workgroup_memory: spv::ZeroInitializeWorkgroupMemoryMode::None,
        force_loop_bounding: false,
        ray_query_initialization_tracking: false,
        trace_ray_argument_validation: false,
        use_storage_input_output_16: false,
        debug_info: None,
        task_dispatch_limits: None,
        mesh_shader_primitive_indices_clamp: false,
        emit_int_div_checks: false,
    };

    let words = spv::write_vec(module, info, &opts, None)
        .map_err(|err| format!("{shader_name}: SPIR-V 1.3 生成失败: {err}"))?;
    if words.first().copied() != Some(0x0723_0203) {
        return Err(format!("{shader_name}: SPIR-V 魔数非法"));
    }
    let mut bytes = Vec::with_capacity(words.len() * 4);
    for w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }

    Ok((
        bytes,
        SpirvAotBindingMap {
            bindings: manifest_bindings,
        },
    ))
}

/// 查找本机 Windows SDK 或 `PATH` / `DXC_PATH` 中的 `dxc.exe`。
pub fn find_dxc() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DXC_PATH") {
        let path = PathBuf::from(p);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(status) = Command::new("dxc").arg("--version").output()
        && status.status.success()
    {
        return Some(PathBuf::from("dxc"));
    }
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if kits_bin.is_dir()
        && let Ok(entries) = std::fs::read_dir(kits_bin)
    {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path().join("x64").join("dxc.exe"))
            .filter(|p| p.is_file())
            .collect();
        versions.sort();
        if let Some(newest) = versions.pop() {
            return Some(newest);
        }
    }
    None
}

/// 调用 `dxc.exe` 将 HLSL SM 6.0 单入口编译为签名 `.dxil` 并立即执行 DXBC 零售校验和校验。
pub fn compile_hlsl_entry_to_dxil(
    dxc: &Path,
    shader_name: &str,
    stage: ShaderStage,
    hlsl_entry: &str,
    hlsl_path: &Path,
    dxil_out_path: &Path,
) -> Result<Vec<u8>, String> {
    let profile = stage_to_dxc_profile(stage)?;
    let output = Command::new(dxc)
        .arg("-T")
        .arg(profile)
        .arg("-E")
        .arg(hlsl_entry)
        .arg("-O3")
        .arg("-Qstrip_debug")
        .arg("-Qstrip_reflect")
        .arg("-Fo")
        .arg(dxil_out_path)
        .arg(hlsl_path)
        .output()
        .map_err(|err| format!("{shader_name}/{hlsl_entry}: 启动 dxc 失败: {err}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "{shader_name}/{hlsl_entry}: dxc ({profile}) 编译失败 (exit={:?}):\n{stderr}\n{stdout}",
            output.status.code()
        ));
    }

    let bytes = std::fs::read(dxil_out_path)
        .map_err(|err| format!("{shader_name}/{hlsl_entry}: 读取生成的 DXIL 失败: {err}"))?;
    validate_dxbc_container(&bytes).map_err(|err| {
        format!("{shader_name}/{hlsl_entry}: 生成的 DXIL 未通过 DXBC 零售校验和验证: {err}")
    })?;
    Ok(bytes)
}

/// DXIL `PSV0` 资源绑定表的审计摘要（用于非空正向断言）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Psv0AuditSummary {
    pub sampler_heaps: u32,
    pub sampler_index_buffers: u32,
    pub raw_srvs: u32,
    pub raw_uavs: u32,
}

/// 解析 DXBC 容器内 `PSV0` 块，断言不存在落入保留比较采样器空间 `space = 1` 的采样器绑定，
/// 且全部标准采样器绑定严格位于 `nagaSamplerHeap[2048]`（`s0..=s2047, space0`）。
pub fn validate_dxil_psv0_samplers(
    shader_name: &str,
    entry_name: &str,
    bytes: &[u8],
) -> Result<Psv0AuditSummary, String> {
    if bytes.len() < 32 {
        return Err(format!("{shader_name}/{entry_name}: DXBC 长度不足 32 字节"));
    }
    let part_count = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]) as usize;
    let mut psv0_payload: Option<&[u8]> = None;
    for idx in 0..part_count {
        let off_pos = 32 + idx * 4;
        if off_pos + 4 > bytes.len() {
            return Err(format!("{shader_name}/{entry_name}: DXBC 块偏移表越界"));
        }
        let part_offset =
            u32::from_le_bytes(bytes[off_pos..off_pos + 4].try_into().unwrap()) as usize;
        if part_offset
            .checked_add(8)
            .is_none_or(|end| end > bytes.len())
        {
            return Err(format!("{shader_name}/{entry_name}: DXBC 块头越界"));
        }
        let fourcc = &bytes[part_offset..part_offset + 4];
        let part_len =
            u32::from_le_bytes(bytes[part_offset + 4..part_offset + 8].try_into().unwrap())
                as usize;
        let payload_end = part_offset
            .checked_add(8)
            .and_then(|s| s.checked_add(part_len))
            .ok_or_else(|| format!("{shader_name}/{entry_name}: DXBC 块长度溢出"))?;
        if payload_end > bytes.len() {
            return Err(format!("{shader_name}/{entry_name}: DXBC 块体越界"));
        }
        if fourcc == b"PSV0" {
            psv0_payload = Some(&bytes[part_offset + 8..payload_end]);
            break;
        }
    }

    let psv = psv0_payload
        .ok_or_else(|| format!("{shader_name}/{entry_name}: DXIL 缺少必选 PSV0 管线校验块"))?;
    if psv.len() < 8 {
        return Err(format!("{shader_name}/{entry_name}: PSV0 块过短"));
    }
    let runtime_info_size = u32::from_le_bytes(psv[0..4].try_into().unwrap()) as usize;
    let res_count_off = 4usize
        .checked_add(runtime_info_size)
        .ok_or_else(|| format!("{shader_name}/{entry_name}: PSV0 runtime_info_size 溢出"))?;
    if res_count_off + 4 > psv.len() {
        return Err(format!(
            "{shader_name}/{entry_name}: PSV0 缺少 resource_count"
        ));
    }
    let resource_count =
        u32::from_le_bytes(psv[res_count_off..res_count_off + 4].try_into().unwrap()) as usize;
    if resource_count == 0 {
        return Ok(Psv0AuditSummary::default());
    }
    let bind_size_off = res_count_off + 4;
    if bind_size_off + 4 > psv.len() {
        return Err(format!(
            "{shader_name}/{entry_name}: PSV0 缺少 resource_bind_info_size"
        ));
    }
    let bind_info_size =
        u32::from_le_bytes(psv[bind_size_off..bind_size_off + 4].try_into().unwrap()) as usize;
    if bind_info_size < 16 {
        return Err(format!(
            "{shader_name}/{entry_name}: PSV0 resource_bind_info_size={bind_info_size} 小于 PSVResourceBindInfo0(16 B)"
        ));
    }
    let table_start = bind_size_off + 4;
    let table_len = resource_count
        .checked_mul(bind_info_size)
        .ok_or_else(|| format!("{shader_name}/{entry_name}: PSV0 资源表大小溢出"))?;
    if table_start
        .checked_add(table_len)
        .is_none_or(|end| end > psv.len())
    {
        return Err(format!("{shader_name}/{entry_name}: PSV0 资源绑定表越界"));
    }

    // DirectXShaderCompiler DxilPipelineStateValidation.h `PSVResourceType`：
    // 1 = Sampler, 2 = CBV, 3 = SRVTyped, 4 = SRVRaw (ByteAddressBuffer),
    // 5 = SRVStructured, 7 = UAVRaw (RWByteAddressBuffer).
    const PSV_RES_TYPE_SAMPLER: u32 = 1;
    const PSV_RES_TYPE_SRV_RAW: u32 = 4;
    const PSV_RES_TYPE_SRV_STRUCTURED: u32 = 5;
    const PSV_RES_TYPE_UAV_RAW: u32 = 7;

    let mut summary = Psv0AuditSummary::default();
    for i in 0..resource_count {
        let base = table_start + i * bind_info_size;
        let res_type = u32::from_le_bytes(psv[base..base + 4].try_into().unwrap());
        let space = u32::from_le_bytes(psv[base + 4..base + 8].try_into().unwrap());
        let lower_bound = u32::from_le_bytes(psv[base + 8..base + 12].try_into().unwrap());
        let upper_bound = u32::from_le_bytes(psv[base + 12..base + 16].try_into().unwrap());
        match res_type {
            PSV_RES_TYPE_SAMPLER => {
                if space == 1 {
                    return Err(format!(
                        "{shader_name}/{entry_name}: DXIL PSV0 检测到被禁用的比较采样器堆绑定 (space=1, s{lower_bound}..=s{upper_bound})"
                    ));
                }
                if space != 0 || lower_bound != 0 || upper_bound != 2047 {
                    return Err(format!(
                        "{shader_name}/{entry_name}: DXIL PSV0 采样器绑定 (space={space}, s{lower_bound}..=s{upper_bound}) 与 nagaSamplerHeap[2048] (space=0, s0..=s2047) 契约不符"
                    ));
                }
                summary.sampler_heaps += 1;
            }
            PSV_RES_TYPE_SRV_RAW => {
                summary.raw_srvs += 1;
            }
            PSV_RES_TYPE_UAV_RAW => {
                summary.raw_uavs += 1;
            }
            PSV_RES_TYPE_SRV_STRUCTURED if space == u32::from(HLSL_SAMPLER_INDEX_BUFFER_SPACE) => {
                summary.sampler_index_buffers += 1;
            }
            _ => {}
        }
    }
    Ok(summary)
}

pub fn verify_shader_psv_contract(
    shader_name: &str,
    spec: &CatalogShaderSpec,
    lowered: &LoweredShader,
    psv: Psv0AuditSummary,
) -> Result<(), String> {
    if spec.samplers.is_empty() {
        if psv.sampler_heaps > 0 || psv.sampler_index_buffers > 0 {
            return Err(format!(
                "{shader_name}: 无采样器着色器意外包含 PSV0 采样器堆或索引缓冲绑定 ({psv:?})"
            ));
        }
    } else if psv.sampler_heaps == 0 || psv.sampler_index_buffers == 0 {
        return Err(format!(
            "{shader_name}: 含采样器着色器未在 PSV0 中观察到 nagaSamplerHeap[2048] 或 space8 索引缓冲 ({psv:?})"
        ));
    }
    let uses_dynamic_storage = lowered
        .binding_manifest
        .msl_entries
        .iter()
        .any(|e| e.sizes_buffer_slot.is_some());
    if uses_dynamic_storage && psv.raw_srvs == 0 && psv.raw_uavs == 0 {
        return Err(format!(
            "{shader_name}: 动态存储缓冲着色器未在 PSV0 中观察到 ByteAddressBuffer/RWByteAddressBuffer RAW 视图 ({psv:?})"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_gpu::{DXBC_BYPASS_DIGEST, DxbcValidationError};

    fn single_entries() -> Vec<CatalogEntryPoint> {
        vec![
            CatalogEntryPoint {
                stage: "vertex".to_owned(),
                name: "vs_main".to_owned(),
            },
            CatalogEntryPoint {
                stage: "fragment".to_owned(),
                name: "fs_main".to_owned(),
            },
        ]
    }

    #[test]
    fn rejects_array_length_in_storage_shader() {
        let wgsl = r#"
@group(0) @binding(0) var<storage, read> items: array<u32>;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(idx), 0.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    let n = arrayLength(&items);
    return vec4<f32>(f32(n), 0.0, 0.0, 1.0);
}
"#;
        let err = lower_wgsl_module("bad_len", wgsl, &single_entries(), &[]).unwrap_err();
        assert!(err.contains("arrayLength"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_comparison_sampler_in_wgsl() {
        let wgsl = r#"
@group(0) @binding(0) var depth_tex: texture_depth_2d;
@group(0) @binding(1) var cmp_samp: sampler_comparison;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(idx), 0.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    let v = textureSampleCompare(depth_tex, cmp_samp, vec2<f32>(0.5, 0.5), 0.5);
    return vec4<f32>(v, v, v, 1.0);
}
"#;
        let err = lower_wgsl_module("bad_cmp", wgsl, &single_entries(), &[]).unwrap_err();
        assert!(err.contains("比较采样器"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_undeclared_sampler_with_fake_missing_bindings_false() {
        let wgsl = r#"
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(idx), 0.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return textureSampleLevel(tex, samp, vec2<f32>(0.5, 0.5), 0.0);
}
"#;
        let err = lower_wgsl_module("missing_samp", wgsl, &single_entries(), &[]).unwrap_err();
        assert!(
            err.contains("未在 shader_catalog.json"),
            "unexpected error: {err}"
        );

        let ok = lower_wgsl_module(
            "declared_samp",
            wgsl,
            &single_entries(),
            &[CatalogSamplerSpec {
                group: 0,
                binding: 1,
                heap_slot: 1,
            }],
        )
        .expect("declared sampler should lower cleanly");
        assert!(ok.hlsl_source.contains("nagaSamplerHeap"));
        assert!(ok.hlsl_source.contains("space8"));
    }

    #[test]
    fn emits_msl_sizes_buffer_slot_30_only_for_entries_using_dynamic_storage() {
        let wgsl = r#"
@group(0) @binding(0) var<storage, read> palette: array<vec4<f32>>;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(idx), 0.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return palette[0u];
}
"#;
        let lowered = lower_wgsl_module("dyn_storage", wgsl, &single_entries(), &[])
            .expect("dynamic storage shader should lower cleanly");
        let vs_map = lowered
            .binding_manifest
            .msl_entries
            .iter()
            .find(|e| e.entry_point == "vs_main")
            .unwrap();
        let fs_map = lowered
            .binding_manifest
            .msl_entries
            .iter()
            .find(|e| e.entry_point == "fs_main")
            .unwrap();
        assert_eq!(vs_map.sizes_buffer_slot, None);
        assert_eq!(vs_map.dummy_sizes_buffer_min_bytes, 0);
        assert_eq!(fs_map.sizes_buffer_slot, Some(30));
        assert!(fs_map.dummy_sizes_buffer_min_bytes >= 64);
        assert!(
            lowered.msl_source.contains("buffer(30)"),
            "expected reserved sizes buffer slot 30 in MSL:\n{}",
            lowered.msl_source
        );
        assert!(
            lowered.hlsl_source.contains("ByteAddressBuffer"),
            "expected ByteAddressBuffer in HLSL:\n{}",
            lowered.hlsl_source
        );
    }

    #[test]
    fn lowers_dual_source_blending_across_all_three_backends() {
        let wgsl = r#"
enable dual_source_blending;

struct DualOut {
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) mask: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(idx), 0.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> DualOut {
    return DualOut(vec4<f32>(1.0, 0.5, 0.25, 1.0), vec4<f32>(0.8, 0.6, 0.4, 1.0));
}
"#;
        let lowered = lower_wgsl_module("dual_src", wgsl, &single_entries(), &[])
            .expect("dual_source_blending must lower cleanly to HLSL/MSL/SPIR-V");
        assert!(
            lowered.hlsl_source.contains("SV_Target1"),
            "expected SV_Target1 in HLSL:\n{}",
            lowered.hlsl_source
        );
        assert!(
            lowered.msl_source.contains("index(1)"),
            "expected index(1) in MSL:\n{}",
            lowered.msl_source
        );
        assert_eq!(&lowered.spirv_bytes[0..4], &0x0723_0203u32.to_le_bytes());
    }

    #[test]
    fn rejects_bypass_dxbc_sentinel() {
        let mut fake = vec![0u8; 48];
        fake[0..4].copy_from_slice(b"DXBC");
        fake[4..20].copy_from_slice(&DXBC_BYPASS_DIGEST);
        fake[20..22].copy_from_slice(&1u16.to_le_bytes());
        fake[24..28].copy_from_slice(&48u32.to_le_bytes());
        assert_eq!(
            validate_dxbc_container(&fake).unwrap_err(),
            DxbcValidationError::BypassSentinelRejected
        );
    }

    #[test]
    fn psv0_validator_accepts_standard_sampler_heap_and_rejects_comparison_space1() {
        fn synth_dxbc_with_psv0(resources: &[(u32, u32, u32, u32)]) -> Vec<u8> {
            let mut psv = Vec::new();
            psv.extend_from_slice(&48u32.to_le_bytes()); // runtime_info_size
            psv.extend_from_slice(&[0u8; 48]);
            psv.extend_from_slice(&(resources.len() as u32).to_le_bytes());
            if !resources.is_empty() {
                psv.extend_from_slice(&24u32.to_le_bytes()); // PSVResourceBindInfo1
                for &(res_type, space, lo, hi) in resources {
                    psv.extend_from_slice(&res_type.to_le_bytes());
                    psv.extend_from_slice(&space.to_le_bytes());
                    psv.extend_from_slice(&lo.to_le_bytes());
                    psv.extend_from_slice(&hi.to_le_bytes());
                    psv.extend_from_slice(&0u64.to_le_bytes());
                }
            }
            let part_offset = 36u32;
            let total_len = 36 + 8 + psv.len();
            let mut dxbc = vec![0u8; 36];
            dxbc[0..4].copy_from_slice(b"DXBC");
            dxbc[20..22].copy_from_slice(&1u16.to_le_bytes());
            dxbc[24..28].copy_from_slice(&(total_len as u32).to_le_bytes());
            dxbc[28..32].copy_from_slice(&1u32.to_le_bytes());
            dxbc[32..36].copy_from_slice(&part_offset.to_le_bytes());
            dxbc.extend_from_slice(b"PSV0");
            dxbc.extend_from_slice(&(psv.len() as u32).to_le_bytes());
            dxbc.extend_from_slice(&psv);
            dxbc
        }

        // Standard sampler heap (type=1, space=0, s0..=s2047) + space8 index buffer (type=5) + raw SRV (type=4).
        let valid = synth_dxbc_with_psv0(&[(1, 0, 0, 2047), (5, 8, 1, 1), (4, 1, 0, 0)]);
        let summary = validate_dxil_psv0_samplers("ok", "fs", &valid).expect("valid PSV0");
        assert_eq!(
            summary,
            Psv0AuditSummary {
                sampler_heaps: 1,
                sampler_index_buffers: 1,
                raw_srvs: 1,
                raw_uavs: 0,
            }
        );

        // Compute shader RAW SRV (type=4) + two RAW UAVs (type=7, u0 & u1) must both be counted.
        let compute_uav = synth_dxbc_with_psv0(&[(4, 0, 0, 0), (7, 0, 0, 0), (7, 0, 1, 1)]);
        let uav_summary =
            validate_dxil_psv0_samplers("cs", "cs_cull", &compute_uav).expect("valid UAV PSV0");
        assert_eq!(
            uav_summary,
            Psv0AuditSummary {
                sampler_heaps: 0,
                sampler_index_buffers: 0,
                raw_srvs: 1,
                raw_uavs: 2,
            }
        );

        // Leaked comparison sampler heap (type=1, space=1, s0..=s2047) must be rejected.
        let leaked_cmp = synth_dxbc_with_psv0(&[(1, 0, 0, 2047), (1, 1, 0, 2047)]);
        let err = validate_dxil_psv0_samplers("bad", "fs", &leaked_cmp).unwrap_err();
        assert!(err.contains("比较采样器堆"), "unexpected error: {err}");
    }
}

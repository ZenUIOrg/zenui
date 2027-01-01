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

use zenui_gpu::{compute_sha256, format_sha256_hex, validate_dxbc_container};

use crate::shaders_compile::{
    CatalogShaderSpec, LoweredShader, Psv0AuditSummary, ShaderCatalog, compile_hlsl_entry_to_dxil,
    find_dxc, lower_wgsl_module, validate_dxil_psv0_samplers, verify_shader_psv_contract,
};
use crate::shaders_manifest::{
    AotBindingManifestJson, AotDxilRecord, AotFileRecord, AotManifestJson, AotShaderRecord,
    generate_aot_rust_module, load_catalog,
};

const NAGA_VERSION: &str = "30.0.2";
const HLSL_SHADER_MODEL: &str = "6.0";
const MSL_VERSION: &str = "2.3";
const SPIRV_VERSION: &str = "1.3";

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

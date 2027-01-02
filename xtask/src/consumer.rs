//! 四模式公共 SDK 与测试宿主纵向隔离 consumer 校验。
//!
//! 在 target 目录内生成四份独立最小 workspace（共享同一 `minimal-consumer-target` 构建缓存），
//! 分别验证垂直组件隔离、单源注册表（ADR-0105）与 `zenui-test` 无 GPU 轻量默认图的四条硬隔离不变量：
//! 1. **Mode 0（裸 `zenui`，`default = []`）**：只编译核心 `Runtime`/`view!`/`RowStoreQuery`，
//!    目标依赖树零 `zenui-ui`、零 `zenui-shadcn`、零 `zenui-behavior`、零 `zenui-css-parse`/
//!    `zenui-css`/`zenui-tailwind`、零 GPU/render/host/windows；
//! 2. **Mode A（1:1 托管 Cargo Feature：`shadcn-button` + `shadcn-label`）**：挂载
//!    `zenui::shadcn::{Button, Label}`，断言 `zenui-shadcn` 仅开启 `button`/`label`（绝不含
//!    `card`/`all`）、`zenui-ui` 仅开启 `_prop`/`button`，且 **`zenui-behavior` 彻底缺席**；
//! 3. **Mode B（`zenui add button --style maia` 源码拷贝模式：`ui-button`）**：直接调用
//!    `zenui_cli::add::add_components` 生成本地拥有的 `components::ui::button::Button` 并完成
//!    编译，断言 **`zenui-shadcn` 与 `zenui-behavior` 双双彻底缺席**；
//! 4. **Mode C（`zenui-test` 默认 `scene` 无头测试宿主）**：挂载 `TestApp::new()` 并构建场景，
//!    断言目标依赖树零 `zenui-gpu`/`zenui-dx12`/`zenui-metal`/`zenui-vulkan`/`wgpu`/`pollster`/
//!    `zenui-windows`/`glifo`/`png`，零 `zenui-ui`/`zenui-shadcn`/`zenui-behavior`/`zenui-demo`，
//!    零 `zenui-css-parse`/`zenui-css`/`zenui-tailwind`，且 `zenui-render` 不开启 `gpu`/`standard`/`full`。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use zenui_cli::add::{AddOptions, add_components};

use crate::metadata::Workspace;

/// Mode 0（裸 `zenui`）：只使用 facade 核心契约与宏，零组件/皮肤/行为依赖。
const BARE_SOURCE: &str = r#"//! 裸 `zenui` consumer：验证 `default = []` 下零组件/皮肤/行为拉入。

#![forbid(unsafe_code)]
#![allow(
    unused_braces,
    reason = "{} is the intentionally supported event-expression syntax"
)]

use zenui::prelude::*;

/// 引用四个契约模块与 facade 根的类型，验证规范路径仍然解析。
pub fn canonical_paths() {
    #[derive(Clone)]
    struct ConsumerRow;
    impl zenui::model::Row for ConsumerRow {
        type Key = u64;
        fn key(&self) -> u64 {
            0
        }
    }
    let _row: Option<zenui::model::RowId> = None;
    let _filter_id: Option<zenui::model::FilterId> = None;
    let _rows: Option<zenui::model::RowSet> = None;
    let _query_fn: fn(
        &zenui::model::Store<ConsumerRow>,
        zenui::model::FilterId,
    ) -> Result<zenui::model::RowSet, zenui::model::StoreError> = zenui::RowStoreQuery::watch_rows;
    let _color: Option<zenui::style::Color> = None;
    let _length: zenui::style::Length = zenui::style::px(1.0);
    let _plan: Option<zenui::view::MountPlan> = None;
    let _snapshot: Option<zenui::presentation::PresentationSnapshot> = None;
}

/// 最小组件：`view!` 的展开只生成 facade 契约路径。
#[component]
pub fn Counter() -> MountResult<MountPlan> {
    let count = signal(0u32);
    let label = memo(move || format!("Count: {}", count.get()));
    view! {
        <view role="main" class="p-4 gap-2">
            <text class="text-lg">{label}</text>
            <button class="px-2 py-1" on:click={move || count.set(count.get() + 1)}>"Add"</button>
        </view>
    }
}

/// 声明一个 headless 窗口；consumer 不创建宿主。
pub fn runtime() -> Runtime {
    let mut runtime = Runtime::new();
    let _ = runtime.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <Counter /> }
        })?;
        Ok(())
    });
    runtime
}
"#;

/// Mode A（1:1 托管特性）：只启用 `shadcn-button` + `shadcn-label`。
const MODE_A_SOURCE: &str = r#"//! Mode A consumer：仅启用 `shadcn-button` 与 `shadcn-label`，零 `zenui-behavior`、零 `Card`。

#![forbid(unsafe_code)]
#![allow(
    unused_braces,
    reason = "{} is the intentionally supported event-expression syntax"
)]

use zenui::prelude::*;
use zenui::shadcn::{Button, ButtonSize, ButtonVariant, Label};

pub fn managed_shadcn_button() -> MountResult<MountPlan> {
    view! {
        <view class="flex items-center gap-2">
            <Label>"Action"</Label>
            <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Save"</Button>
        </view>
    }
}
"#;

/// Mode B（拷贝模式）：挂载由 `zenui add button --style maia` 生成的本地组件，仅启用 `ui-button`。
const MODE_B_SOURCE: &str = r#"//! Mode B consumer：使用拷贝生成的本地 Maia `Button`，零 `zenui-shadcn`、零 `zenui-behavior`。

#![forbid(unsafe_code)]
#![allow(
    unused_braces,
    reason = "{} is the intentionally supported event-expression syntax"
)]

pub mod components;

use components::ui::button::{Button, ButtonSize, ButtonVariant};
use zenui::prelude::*;

pub fn owned_copy_in_button() -> MountResult<MountPlan> {
    view! {
        <Button variant={ButtonVariant::Default} size={ButtonSize::Default}>
            "Owned Maia Button"
        </Button>
    }
}
"#;

/// Mode C（`zenui-test` 默认 `scene`）：挂载无头 `TestApp`，零 GPU/UI/shadcn/Tailwind/demo。
const MODE_C_SOURCE: &str = r#"//! Mode C consumer：`zenui-test` 默认 `scene` 零 GPU、零 UI/shadcn/behavior/Tailwind/demo。

#![forbid(unsafe_code)]
#![allow(
    unused_braces,
    reason = "{} is the intentionally supported event-expression syntax"
)]

use zenui::prelude::*;
use zenui_test::TestApp;

pub fn headless_smoke() -> String {
    let mut app = TestApp::new();
    app.mount_headless(|| {
        view! {
            <view class="p-4">
                <text>"minimal test host"</text>
            </view>
        }
    })
    .expect("mount headless");
    let root = app.root();
    let tree = root.tree().expect("tree");
    tree.roots[0].children[0].text.clone()
}
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConsumerMode {
    Bare,
    ManagedShadcnButton,
    CopyInUiButton,
    MinimalTestHost,
}

impl ConsumerMode {
    const fn label(self) -> &'static str {
        match self {
            Self::Bare => "裸 zenui（default = []）",
            Self::ManagedShadcnButton => "Mode A（shadcn-button + shadcn-label）",
            Self::CopyInUiButton => "Mode B（zenui add button --style maia + ui-button）",
            Self::MinimalTestHost => "Mode C（zenui-test 默认 scene，零 GPU/UI/shadcn/Tailwind）",
        }
    }
}

pub fn check(workspace: &Workspace) -> Result<Vec<String>, Vec<String>> {
    let base = workspace
        .target_directory
        .join("xtask")
        .join("minimal-consumer");
    let result = run(workspace, &base);
    // 源码每次重新生成；target 目录保留在构建目录里，连续检查复用依赖编译。
    if let Err(error) = fs::remove_dir_all(&base)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!(
            "警告：无法删除临时 consumer 目录 {}：{error}",
            base.display()
        );
    }
    result
}

fn run(workspace: &Workspace, base: &Path) -> Result<Vec<String>, Vec<String>> {
    if let Err(error) = fs::remove_dir_all(base)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(vec![format!(
            "无法清理临时 consumer 目录 {}：{error}",
            base.display()
        )]);
    }

    let target = base
        .parent()
        .expect("consumer directory has a parent")
        .join("minimal-consumer-target");
    let facade_path = workspace
        .root
        .join("crates")
        .join("zenui")
        .to_string_lossy()
        .replace('\\', "/");
    let test_host_path = workspace
        .root
        .join("crates")
        .join("test")
        .to_string_lossy()
        .replace('\\', "/");

    let mut violations = Vec::new();

    // 1. Mode 0: 裸 zenui（default = []）
    check_mode_crate(
        &base.join("mode-bare"),
        "zenui-consumer-bare",
        &facade_path,
        None,
        &[],
        BARE_SOURCE,
        None,
        &target,
        ConsumerMode::Bare,
        &mut violations,
    );

    // 2. Mode A: 1:1 托管特性（shadcn-button + shadcn-label）
    check_mode_crate(
        &base.join("mode-a-managed"),
        "zenui-consumer-mode-a",
        &facade_path,
        None,
        &["shadcn-button", "shadcn-label"],
        MODE_A_SOURCE,
        None,
        &target,
        ConsumerMode::ManagedShadcnButton,
        &mut violations,
    );

    // 3. Mode B: `zenui add button --style maia` 源码拷贝模式（仅 ui-button，零 zenui-shadcn）
    let mode_b_dir = base.join("mode-b-copyin");
    let ui_out = mode_b_dir.join("src").join("components").join("ui");
    let copy_report = add_components(&AddOptions {
        registry_dir: workspace.root.join("registry"),
        out_dir: ui_out,
        style: "maia".to_owned(),
        components: vec!["button".to_owned()],
        dry_run: false,
        overwrite: true,
        validate_css: false,
    });
    match copy_report {
        Ok(report) => {
            let feats: Vec<&str> = report.ui_features.iter().map(String::as_str).collect();
            if feats != ["ui-button"] {
                violations.push(format!(
                    "Mode B：`zenui add button --style maia` 应仅要求 [\"ui-button\"]，实际为 {feats:?}"
                ));
            }
            check_mode_crate(
                &mode_b_dir,
                "zenui-consumer-mode-b",
                &facade_path,
                None,
                &feats,
                MODE_B_SOURCE,
                Some("pub mod ui;\n"),
                &target,
                ConsumerMode::CopyInUiButton,
                &mut violations,
            );
        }
        Err(err) => violations.push(format!("Mode B 生成拷贝组件失败：{err}")),
    }

    // 4. Mode C: `zenui-test` 默认 `scene` 最小消费者（零 GPU/DX12/wgpu/UI/shadcn/behavior/Tailwind/demo）
    check_mode_crate(
        &base.join("mode-c-test-host"),
        "zenui-consumer-mode-c",
        &facade_path,
        Some(&test_host_path),
        &[],
        MODE_C_SOURCE,
        None,
        &target,
        ConsumerMode::MinimalTestHost,
        &mut violations,
    );

    if violations.is_empty() {
        Ok(vec![
            "四模式最小 consumer 全部通过：Bare 零 ui/shadcn/behavior；Mode A（shadcn-button + shadcn-label）零 behavior/card；Mode B（zenui add button --style maia + ui-button）零 shadcn/behavior；Mode C（zenui-test 默认 scene）零 gpu/dx12/wgpu/ui/shadcn/behavior/tailwind/demo"
                .to_owned(),
        ])
    } else {
        Err(violations)
    }
}

#[allow(clippy::too_many_arguments)]
fn check_mode_crate(
    dir: &Path,
    pkg_name: &str,
    facade_path: &str,
    test_host_path: Option<&str>,
    features: &[&str],
    lib_source: &str,
    components_mod: Option<&str>,
    target: &Path,
    mode: ConsumerMode,
    violations: &mut Vec<String>,
) {
    let src_dir = dir.join("src");
    if let Err(error) = fs::create_dir_all(&src_dir) {
        violations.push(format!(
            "{}：无法创建目录 {}：{error}",
            mode.label(),
            src_dir.display()
        ));
        return;
    }
    if let Some(comp_mod) = components_mod {
        let comp_dir = src_dir.join("components");
        if let Err(error) = fs::create_dir_all(&comp_dir)
            .and_then(|()| fs::write(comp_dir.join("mod.rs"), comp_mod))
        {
            violations.push(format!(
                "{}：无法写入 components/mod.rs：{error}",
                mode.label()
            ));
            return;
        }
    }

    let features_clause = if features.is_empty() {
        String::new()
    } else {
        let quoted: Vec<String> = features.iter().map(|f| format!("\"{f}\"")).collect();
        format!(", features = [{}]", quoted.join(", "))
    };
    let manifest = dir.join("Cargo.toml");
    let test_host_dep = test_host_path
        .map(|path| format!("zenui-test = {{ path = \"{path}\" }}\n"))
        .unwrap_or_default();
    let manifest_text = format!(
        "[package]\nname = \"{pkg_name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[dependencies]\nzenui = {{ path = \"{facade_path}\", default-features = false{features_clause} }}\n{test_host_dep}\n[workspace]\n"
    );
    if let Err(error) = fs::write(&manifest, manifest_text) {
        violations.push(format!(
            "{}：无法写入 {}：{error}",
            mode.label(),
            manifest.display()
        ));
        return;
    }
    if let Err(error) = fs::write(src_dir.join("lib.rs"), lib_source) {
        violations.push(format!("{}：无法写入 lib.rs：{error}", mode.label()));
        return;
    }

    let status = Command::new(env!("CARGO"))
        .args(["check", "--quiet", "--manifest-path"])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(target)
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_PROFILE_DEV_DEBUG", "0")
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => {
            violations.push(format!("{} 编译失败（{status}）", mode.label()));
            return;
        }
        Err(error) => {
            violations.push(format!("{} 无法运行 cargo check：{error}", mode.label()));
            return;
        }
    }

    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(&manifest)
        .output();
    match output {
        Ok(output) if output.status.success() => {
            match serde_json::from_slice::<serde_json::Value>(&output.stdout) {
                Ok(metadata) => check_tree(&metadata, mode, violations),
                Err(error) => {
                    violations.push(format!("{} 无法解析 metadata：{error}", mode.label()))
                }
            }
        }
        Ok(output) => violations.push(format!(
            "{} 的 cargo metadata 失败：{}",
            mode.label(),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(error) => violations.push(format!("{} 无法运行 cargo metadata：{error}", mode.label())),
    }

    let tree_output = Command::new(env!("CARGO"))
        .args(["tree", "--manifest-path"])
        .arg(&manifest)
        .args([
            "--edges",
            "normal,no-proc-macro",
            "--prefix",
            "none",
            "--format",
            "{p} [{f}]",
        ])
        .output();
    match tree_output {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            check_target_tree(&stdout, mode, violations);
        }
        Ok(output) => violations.push(format!(
            "{} 的 cargo tree 失败：{}",
            mode.label(),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(error) => violations.push(format!("{} 无法运行 cargo tree：{error}", mode.label())),
    }
}

fn check_tree(metadata: &serde_json::Value, mode: ConsumerMode, violations: &mut Vec<String>) {
    let names: Vec<&str> = metadata["packages"]
        .as_array()
        .map(|packages| {
            packages
                .iter()
                .filter_map(|package| package["name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    if !names.contains(&"zenui") {
        violations.push(format!("{} 的依赖树里没有 zenui", mode.label()));
    }
    let forbidden_crates: &[&str] = if mode == ConsumerMode::MinimalTestHost {
        &[
            "zenui-gpu",
            "zenui-dx12",
            "zenui-metal",
            "zenui-vulkan",
            "zenui-icons-lucide-catalog",
            "wgpu",
            "pollster",
            "zenui-windows",
            "zenui-demo",
            "glifo",
            "png",
        ]
    } else {
        &[
            "zenui-gpu",
            "zenui-dx12",
            "zenui-metal",
            "zenui-vulkan",
            "zenui-icons-lucide-catalog",
            "zenui-render",
            "zenui-host",
            "zenui-windows",
        ]
    };
    for forbidden in forbidden_crates {
        if names.contains(forbidden) {
            violations.push(format!(
                "{} 的依赖树包含 {forbidden}；该隔离模式不得链接它",
                mode.label()
            ));
        }
    }
    let Some(root) = metadata["resolve"]["root"].as_str() else {
        violations.push(format!("{} 的 metadata 缺少 resolve.root", mode.label()));
        return;
    };
    let Some(node) = metadata["resolve"]["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|node| node["id"].as_str() == Some(root)))
    else {
        violations.push(format!("{} 的 metadata 缺少根节点", mode.label()));
        return;
    };
    let mut direct: Vec<&str> = node["deps"]
        .as_array()
        .map(|deps| {
            deps.iter()
                .filter_map(|dependency| dependency["name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    direct.sort_unstable();
    let expected_direct: &[&str] = if mode == ConsumerMode::MinimalTestHost {
        &["zenui", "zenui_test"]
    } else {
        &["zenui"]
    };
    if direct != expected_direct {
        violations.push(format!(
            "{} 的直接依赖必须为 {expected_direct:?}，实际为 {direct:?}",
            mode.label()
        ));
    }
}

/// 校验目标侧（不含 proc-macro 宿主侧）依赖树：
/// - 所有模式禁止 `zenui-css-parse` / `zenui-css` / `zenui-tailwind`，且 `zenui-style` 不得开启
///   `runtime-css` / `cssom-trace` / `blob-encode`；非 `MinimalTestHost` 模式同时禁止
///   `enforce-render-caps`（`MinimalTestHost` 通过 `zenui-render/minimal` 合法开启 `enforce-render-caps`）；
/// - `Bare`：禁止 `zenui-ui`、`zenui-shadcn` 与 `zenui-behavior`；
/// - `ManagedShadcnButton`：禁止 `zenui-behavior`，且 `zenui-shadcn` 不得激活 `card`/`all`、
///   `zenui-ui` 仅激活 `_prop`/`button`；
/// - `CopyInUiButton`：禁止 `zenui-shadcn` 与 `zenui-behavior`，且 `zenui-ui` 仅激活 `_prop`/`button`；
/// - `MinimalTestHost`：禁止 GPU/UI/shadcn/behavior/Tailwind/demo/`glifo`/`png`/`slotmap`，且
///   `zenui-render` 仅允许 `minimal`/`system-fonts`。
fn check_target_tree(tree_stdout: &str, mode: ConsumerMode, violations: &mut Vec<String>) {
    let mut saw_style = false;
    let mut saw_ui = false;
    let mut saw_shadcn = false;
    let mut saw_render = false;
    let mut reported = BTreeSet::new();

    for line in tree_stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(name) = trimmed.split_whitespace().next() else {
            continue;
        };
        let feats = parse_tree_features(trimmed);

        if matches!(name, "zenui-css-parse" | "zenui-css" | "zenui-tailwind")
            && reported.insert(format!("crate:{name}"))
        {
            violations.push(format!(
                "{} 的目标侧依赖树包含 {name}；默认静态应用不得链接 CSS 样式表解析器或运行期 Tailwind 编译器",
                mode.label()
            ));
        }
        if matches!(
            name,
            "zenui-gpu"
                | "zenui-dx12"
                | "zenui-metal"
                | "zenui-vulkan"
                | "zenui-icons-lucide-catalog"
                | "roxmltree"
                | "svgtypes"
                | "wgpu"
                | "pollster"
                | "zenui-windows"
                | "zenui-demo"
                | "glifo"
                | "png"
                | "slotmap"
        ) && reported.insert(format!("crate:{name}"))
        {
            violations.push(format!(
                "{} 的目标侧依赖树包含 {name}；该隔离模式不得链接 GPU/平台/示例/旧 PNG/目录表/XML 解析依赖",
                mode.label()
            ));
        }
        if name == "zenui-behavior" && reported.insert("crate:zenui-behavior".to_owned()) {
            violations.push(format!(
                "{} 的目标侧依赖树包含 zenui-behavior；该模式不得拉入行为状态机 crate",
                mode.label()
            ));
        }
        if name == "zenui-render" {
            saw_render = true;
            if mode == ConsumerMode::MinimalTestHost {
                for feat in &feats {
                    if !matches!(feat.as_str(), "minimal" | "system-fonts")
                        && reported.insert(format!("render-feat:{feat}"))
                    {
                        violations.push(format!(
                            "{} 的目标侧 zenui-render 意外开启了多余特性 `{feat}`（仅允许 minimal / system-fonts）",
                            mode.label()
                        ));
                    }
                }
            }
        }
        if name == "zenui-ui" {
            saw_ui = true;
            if matches!(mode, ConsumerMode::Bare | ConsumerMode::MinimalTestHost)
                && reported.insert("crate:zenui-ui".to_owned())
            {
                violations.push(format!(
                    "{} 的目标侧依赖树包含 zenui-ui；该模式必须零组件拉入",
                    mode.label()
                ));
            } else if matches!(
                mode,
                ConsumerMode::ManagedShadcnButton | ConsumerMode::CopyInUiButton
            ) {
                for feat in &feats {
                    if !matches!(feat.as_str(), "default" | "_prop" | "button")
                        && reported.insert(format!("ui-feat:{feat}"))
                    {
                        violations.push(format!(
                            "{} 的目标侧 zenui-ui 意外开启了多余特性 `{feat}`",
                            mode.label()
                        ));
                    }
                }
            }
        }
        if name == "zenui-shadcn" {
            saw_shadcn = true;
            if matches!(
                mode,
                ConsumerMode::Bare | ConsumerMode::CopyInUiButton | ConsumerMode::MinimalTestHost
            ) && reported.insert("crate:zenui-shadcn".to_owned())
            {
                violations.push(format!(
                    "{} 的目标侧依赖树包含 zenui-shadcn；该模式必须零 zenui-shadcn 依赖",
                    mode.label()
                ));
            } else if mode == ConsumerMode::ManagedShadcnButton {
                for feat in &feats {
                    if !matches!(feat.as_str(), "default" | "button" | "label")
                        && reported.insert(format!("shadcn-feat:{feat}"))
                    {
                        violations.push(format!(
                            "{} 的目标侧 zenui-shadcn 意外开启了多余特性 `{feat}`（未请求组件不得编译）",
                            mode.label()
                        ));
                    }
                }
            }
        }
        if name == "zenui-style" {
            saw_style = true;
            for feat in &feats {
                let forbidden_style_feat = if mode == ConsumerMode::MinimalTestHost {
                    matches!(feat.as_str(), "runtime-css" | "cssom-trace" | "blob-encode")
                } else {
                    matches!(
                        feat.as_str(),
                        "runtime-css" | "cssom-trace" | "blob-encode" | "enforce-render-caps"
                    )
                };
                if forbidden_style_feat && reported.insert(format!("style-feat:{feat}")) {
                    violations.push(format!(
                        "{} 的目标侧 zenui-style 不得开启 `{feat}` feature",
                        mode.label()
                    ));
                }
            }
        }
    }

    if !saw_style {
        violations.push(format!("{} 的目标侧依赖树缺少 zenui-style", mode.label()));
    }
    if mode == ConsumerMode::MinimalTestHost && !saw_render {
        violations.push(format!(
            "{} 的目标侧依赖树应包含无 GPU 的 zenui-render",
            mode.label()
        ));
    }
    if mode == ConsumerMode::ManagedShadcnButton && (!saw_shadcn || !saw_ui) {
        violations.push(format!(
            "{} 的目标侧依赖树应包含 zenui-shadcn 与 zenui-ui",
            mode.label()
        ));
    }
    if mode == ConsumerMode::CopyInUiButton && !saw_ui {
        violations.push(format!("{} 的目标侧依赖树应包含 zenui-ui", mode.label()));
    }
}

fn parse_tree_features(line: &str) -> Vec<String> {
    let Some(open) = line.rfind('[') else {
        return Vec::new();
    };
    let Some(close) = line[open + 1..].find(']') else {
        return Vec::new();
    };
    line[open + 1..open + 1 + close]
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_consumer_tree_rejects_gpu_and_dx12_crates() {
        let metadata = serde_json::json!({
            "packages": [
                { "name": "zenui" },
                { "name": "zenui-gpu" },
                { "name": "zenui-dx12" },
                { "name": "zenui-metal" },
                { "name": "zenui-vulkan" }
            ],
            "resolve": {
                "root": "consumer",
                "nodes": [
                    {
                        "id": "consumer",
                        "deps": [{ "name": "zenui" }]
                    }
                ]
            }
        });
        let mut violations = Vec::new();
        check_tree(&metadata, ConsumerMode::Bare, &mut violations);
        for forbidden in ["zenui-gpu", "zenui-dx12", "zenui-metal", "zenui-vulkan"] {
            assert!(
                violations.iter().any(|message| message.contains(forbidden)),
                "{violations:?}"
            );
        }
    }

    #[test]
    fn bare_mode_rejects_ui_shadcn_and_behavior() {
        let sample = "\
zenui-consumer-bare v0.0.0 []
zenui v0.1.0 []
zenui-style v0.1.0 [default]
zenui-ui v0.1.0 [button]
zenui-shadcn v0.1.0 [button]
zenui-behavior v0.1.0 [kernel]
";
        let mut violations = Vec::new();
        check_target_tree(sample, ConsumerMode::Bare, &mut violations);
        for needle in ["zenui-ui", "zenui-shadcn", "zenui-behavior"] {
            assert!(
                violations.iter().any(|m| m.contains(needle)),
                "expected violation for {needle}, got {violations:?}"
            );
        }
    }

    #[test]
    fn mode_a_and_mode_b_accept_minimal_isolated_trees_and_reject_leaks() {
        let mode_a_ok = "\
zenui-consumer-mode-a v0.0.0 []
zenui v0.1.0 [shadcn,shadcn-button,shadcn-label]
zenui-style v0.1.0 [default]
zenui-shadcn v0.1.0 [button,default,label]
zenui-ui v0.1.0 [_prop,button,default]
";
        let mut v = Vec::new();
        check_target_tree(mode_a_ok, ConsumerMode::ManagedShadcnButton, &mut v);
        assert!(v.is_empty(), "{v:?}");

        let mode_a_bad = "\
zenui-consumer-mode-a v0.0.0 []
zenui v0.1.0 [shadcn,shadcn-button,shadcn-label]
zenui-style v0.1.0 [default]
zenui-shadcn v0.1.0 [button,card,label]
zenui-ui v0.1.0 [_prop,button,dialog]
zenui-behavior v0.1.0 [kernel]
";
        let mut v = Vec::new();
        check_target_tree(mode_a_bad, ConsumerMode::ManagedShadcnButton, &mut v);
        for needle in ["`card`", "`dialog`", "zenui-behavior"] {
            assert!(
                v.iter().any(|m| m.contains(needle)),
                "expected {needle} in {v:?}"
            );
        }

        let mode_b_ok = "\
zenui-consumer-mode-b v0.0.0 []
zenui v0.1.0 [ui,ui-button]
zenui-style v0.1.0 [default]
zenui-ui v0.1.0 [_prop,button,default]
";
        let mut v = Vec::new();
        check_target_tree(mode_b_ok, ConsumerMode::CopyInUiButton, &mut v);
        assert!(v.is_empty(), "{v:?}");

        let mode_b_bad = "\
zenui-consumer-mode-b v0.0.0 []
zenui v0.1.0 [ui,ui-button]
zenui-style v0.1.0 [default]
zenui-shadcn v0.1.0 [button]
zenui-ui v0.1.0 [_prop,button]
";
        let mut v = Vec::new();
        check_target_tree(mode_b_bad, ConsumerMode::CopyInUiButton, &mut v);
        assert!(
            v.iter().any(|m| m.contains("zenui-shadcn")),
            "expected zenui-shadcn rejection in {v:?}"
        );
    }

    #[test]
    fn target_tree_rejects_css_parse_tailwind_and_style_runtime_features() {
        let sample = "\
zenui-minimal-consumer v0.0.0 []
zenui v0.1.0 [default,dynamic-class]
zenui-style v0.1.0 (E:\\code\\[work]\\crates\\style) [blob-encode, cssom-trace runtime-css, enforce-render-caps] (*)
zenui-css-parse v0.1.0 []
zenui-css v0.1.0 []
zenui-tailwind v0.1.0 []
";
        let mut violations = Vec::new();
        check_target_tree(sample, ConsumerMode::Bare, &mut violations);
        for needle in [
            "zenui-css-parse",
            "zenui-css",
            "zenui-tailwind",
            "`runtime-css`",
            "`cssom-trace`",
            "`blob-encode`",
            "`enforce-render-caps`",
        ] {
            assert!(
                violations.iter().any(|m| m.contains(needle)),
                "expected violation containing {needle}, got {violations:?}"
            );
        }
    }

    #[test]
    fn mode_c_test_host_accepts_minimal_no_gpu_tree_and_rejects_gpu_ui_tailwind_leaks() {
        let mode_c_meta = serde_json::json!({
            "packages": [
                { "name": "zenui" },
                { "name": "zenui-test" },
                { "name": "zenui-render" }
            ],
            "resolve": {
                "root": "consumer",
                "nodes": [
                    {
                        "id": "consumer",
                        "deps": [
                            { "name": "zenui" },
                            { "name": "zenui_test" }
                        ]
                    }
                ]
            }
        });
        let mut meta_v = Vec::new();
        check_tree(&mode_c_meta, ConsumerMode::MinimalTestHost, &mut meta_v);
        assert!(meta_v.is_empty(), "{meta_v:?}");

        let mode_c_ok = "\
zenui-consumer-mode-c v0.0.0 []
zenui v0.1.0 []
zenui-test v0.1.0 [default,scene]
zenui-render v0.1.0 [minimal,system-fonts]
zenui-style v0.1.0 [default,enforce-render-caps]
";
        let mut ok_v = Vec::new();
        check_target_tree(mode_c_ok, ConsumerMode::MinimalTestHost, &mut ok_v);
        assert!(ok_v.is_empty(), "{ok_v:?}");

        let mode_c_bad = "\
zenui-consumer-mode-c v0.0.0 []
zenui v0.1.0 [dynamic-class]
zenui-test v0.1.0 [default,scene]
zenui-render v0.1.0 [bitmap-glyphs,gpu,minimal,standard,system-fonts]
zenui-gpu v0.1.0 []
zenui-dx12 v0.1.0 []
zenui-ui v0.1.0 [button]
zenui-shadcn v0.1.0 [button]
zenui-tailwind v0.1.0 []
zenui-demo v0.1.0 []
slotmap v1.1.1 []
zenui-style v0.1.0 [default,enforce-render-caps]
";
        let mut bad_v = Vec::new();
        check_target_tree(mode_c_bad, ConsumerMode::MinimalTestHost, &mut bad_v);
        for needle in [
            "zenui-gpu",
            "zenui-dx12",
            "zenui-ui",
            "zenui-shadcn",
            "zenui-tailwind",
            "zenui-demo",
            "slotmap",
            "`bitmap-glyphs`",
            "`gpu`",
            "`standard`",
        ] {
            assert!(
                bad_v.iter().any(|m| m.contains(needle)),
                "expected {needle} rejection in {bad_v:?}"
            );
        }
    }
}

//! 最小公共 SDK consumer。
//!
//! 在 target 目录内生成一个独立 workspace，只声明 `zenui` path 依赖，编译
//! canonical path 与 `view!` 的最小程序；随后读取它自己的依赖树，确认没有
//! 直接内部 crate，也没有 gpu/dx12/render/host/windows 进入 headless 依赖图。

use std::fs;
use std::path::Path;
use std::process::Command;

use crate::metadata::Workspace;

/// 只使用 facade 的公开入口；编译失败即表示规范路径或依赖边界被破坏。
const SOURCE: &str = r#"//! 最小公共 SDK consumer：只依赖 `zenui`。
//!
//! `zenui::model`、`zenui::style`、`zenui::view`、`zenui::presentation` 与
//! `zenui::prelude` 是应用可见的规范入口；本文件不引用实现 crate 的路径。

#![forbid(unsafe_code)]
#![allow(
    unused_braces,
    reason = "{} is the intentionally supported event-expression syntax"
)]

use zenui::prelude::*;
use zenui::shadcn::Label;
use zenui::ui::Button;

/// 引用四个契约模块与 facade 根的类型，验证路径仍然解析。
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
    // 行为层只经 facade 暴露；当前没有导出项，路径解析本身就是契约。
    use zenui::ui::behavior as _;
}

/// 组件层与皮肤层只经 facade 进入 consumer，同时证明 `zenui::ui` 与 `zenui::shadcn` 两条公共路径。
pub fn ui_component() -> MountResult<MountPlan> {
    view! {
        <view>
            <Label>"shadcn"</Label>
            <Button>"ui"</Button>
        </view>
    }
}

/// 一个最小组件：`view!` 的展开只生成 facade 契约路径。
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
    let mut violations = Vec::new();
    if let Err(error) = fs::remove_dir_all(base)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(vec![format!(
            "无法清理临时 consumer 目录 {}：{error}",
            base.display()
        )]);
    }
    let source_dir = base.join("src");
    if let Err(error) = fs::create_dir_all(&source_dir) {
        return Err(vec![format!(
            "无法创建临时 consumer 目录 {}：{error}",
            source_dir.display()
        )]);
    }
    let facade = workspace.root.join("crates").join("zenui");
    let manifest = base.join("Cargo.toml");
    let manifest_text = format!(
        "[package]\nname = \"zenui-minimal-consumer\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[dependencies]\nzenui = {{ path = \"{}\" }}\n\n[workspace]\n",
        facade.to_string_lossy().replace('\\', "/")
    );
    if let Err(error) = fs::write(&manifest, manifest_text) {
        return Err(vec![format!("无法写入 {}：{error}", manifest.display())]);
    }
    if let Err(error) = fs::write(source_dir.join("lib.rs"), SOURCE) {
        return Err(vec![format!("无法写入最小 consumer 源码：{error}")]);
    }

    let target = base
        .parent()
        .expect("consumer directory has a parent")
        .join("minimal-consumer-target");
    let status = Command::new(env!("CARGO"))
        .args(["check", "--quiet", "--manifest-path"])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target)
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_PROFILE_DEV_DEBUG", "0")
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => violations.push(format!("最小 consumer 编译失败（{status}）")),
        Err(error) => violations.push(format!("无法运行最小 consumer 的 cargo check：{error}")),
    }
    if !violations.is_empty() {
        return Err(violations);
    }

    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(&manifest)
        .output();
    let output = match output {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            return Err(vec![format!(
                "最小 consumer 的 cargo metadata 失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            )]);
        }
        Err(error) => return Err(vec![format!("无法运行 cargo metadata：{error}")]),
    };
    let metadata: serde_json::Value = match serde_json::from_slice(&output.stdout) {
        Ok(metadata) => metadata,
        Err(error) => return Err(vec![format!("无法解析最小 consumer 的 metadata：{error}")]),
    };
    check_tree(&metadata, &mut violations);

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
            check_target_tree(&stdout, &mut violations);
        }
        Ok(output) => {
            return Err(vec![format!(
                "最小 consumer 的 cargo tree 失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            )]);
        }
        Err(error) => return Err(vec![format!("无法运行 cargo tree：{error}")]),
    }

    if violations.is_empty() {
        Ok(vec![
            "最小 consumer：只直接依赖 zenui；依赖树不含 zenui-gpu / zenui-dx12 / zenui-metal / zenui-vulkan / zenui-render / zenui-host / zenui-windows；目标侧不含 zenui-css-parse / zenui-css / zenui-tailwind 且 zenui-style 未开启 runtime-css / cssom-trace / blob-encode / enforce-render-caps"
                .to_owned(),
        ])
    } else {
        Err(violations)
    }
}

fn check_tree(metadata: &serde_json::Value, violations: &mut Vec<String>) {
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
        violations.push("最小 consumer 的依赖树里没有 zenui".to_owned());
    }
    for forbidden in [
        "zenui-gpu",
        "zenui-dx12",
        "zenui-metal",
        "zenui-vulkan",
        "zenui-render",
        "zenui-host",
        "zenui-windows",
    ] {
        if names.contains(&forbidden) {
            violations.push(format!(
                "最小 consumer 的 headless 依赖树包含 {forbidden}；facade 不得链接它"
            ));
        }
    }
    let Some(root) = metadata["resolve"]["root"].as_str() else {
        violations.push("最小 consumer 的 metadata 缺少 resolve.root".to_owned());
        return;
    };
    let Some(node) = metadata["resolve"]["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|node| node["id"].as_str() == Some(root)))
    else {
        violations.push("最小 consumer 的 metadata 缺少根节点".to_owned());
        return;
    };
    let direct: Vec<&str> = node["deps"]
        .as_array()
        .map(|deps| {
            deps.iter()
                .filter_map(|dependency| dependency["name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    if direct != ["zenui"] {
        violations.push(format!(
            "最小 consumer 的直接依赖必须只有 zenui，实际为 {direct:?}"
        ));
    }
}

/// 校验最小静态 consumer 的目标侧（不含 proc-macro 宿主侧）依赖树：
/// 禁止 `zenui-css-parse` / `zenui-css` / `zenui-tailwind` 进入默认目标二进制，
/// 且 `zenui-style` 不得开启 `runtime-css` / `cssom-trace` / `blob-encode`。
fn check_target_tree(tree_stdout: &str, violations: &mut Vec<String>) {
    let mut saw_style = false;
    let mut reported = std::collections::BTreeSet::new();
    for line in tree_stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(name) = trimmed.split_whitespace().next() else {
            continue;
        };
        if matches!(name, "zenui-css-parse" | "zenui-css" | "zenui-tailwind")
            && reported.insert(format!("crate:{name}"))
        {
            violations.push(format!(
                "最小 consumer 的目标侧依赖树包含 {name}；默认静态应用不得链接 CSS 样式表解析器或运行期 Tailwind 编译器"
            ));
        }
        if name == "zenui-style" {
            saw_style = true;
            if let Some(open) = trimmed.rfind('[')
                && let Some(close) = trimmed[open + 1..].find(']')
            {
                let features = &trimmed[open + 1..open + 1 + close];
                for feat in features
                    .split(|c: char| c == ',' || c.is_ascii_whitespace())
                    .filter(|f| !f.is_empty())
                {
                    if matches!(
                        feat,
                        "runtime-css" | "cssom-trace" | "blob-encode" | "enforce-render-caps"
                    ) && reported.insert(format!("style-feat:{feat}"))
                    {
                        violations.push(format!(
                            "最小 consumer 的目标侧 zenui-style 不得开启 `{feat}` feature"
                        ));
                    }
                }
            }
        }
    }
    if !saw_style {
        violations.push("最小 consumer 的目标侧依赖树缺少 zenui-style".to_owned());
    }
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
        check_tree(&metadata, &mut violations);
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-gpu")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-dx12")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-metal")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-vulkan")),
            "{violations:?}"
        );
    }

    #[test]
    fn target_tree_accepts_minimal_static_graph() {
        let sample = "\
zenui-minimal-consumer v0.0.0 (E:\\code\\[work]\\consumer) []
zenui v0.1.0 (E:\\code\\[work]\\crates\\zenui) [default]
zenui-style v0.1.0 (E:\\code\\[work]\\crates\\style) [default] (*)
zenui-css-ir v0.1.0 (E:\\code\\[work]\\crates\\css-ir) []
zenui-css-value-parse v0.1.0 (E:\\code\\[work]\\crates\\css-value-parse) []
";
        let mut violations = Vec::new();
        check_target_tree(sample, &mut violations);
        assert!(violations.is_empty(), "{violations:?}");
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
        check_target_tree(sample, &mut violations);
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
}

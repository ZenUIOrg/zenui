//! 模板与根 workspace 的 drift 检查。
//!
//! 模板是独立 workspace；工具链、包元数据与 profile 若静默分叉，CI 的模板
//! 构建就会和根 workspace 验证不同的编译条件。模板被复制到仓库外时
//! 找不到根清单，检查直接跳过。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// 仓库根；`templates/minimal-app` 的测试工作目录是包根。
///
/// 根清单是虚拟 workspace：facade 包位于 `crates/zenui`。两个文件都在
/// 才视为仓库内；复制到仓库外时根清单缺失，检查跳过。
fn repo_root() -> Option<PathBuf> {
    let root = Path::new("../..");
    let manifest = fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let facade = fs::read_to_string(root.join("crates/zenui/Cargo.toml")).ok()?;
    (manifest.contains("[workspace]") && facade.contains("name = \"zenui\""))
        .then(|| root.to_path_buf())
}

fn normalized(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `[profile.<family>]` 及其所有子表的非注释行。
fn profiles(manifest: &str, family: &str) -> BTreeMap<String, Vec<String>> {
    let prefix = format!("profile.{family}");
    let mut profiles = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            let name = line.trim_matches(['[', ']']).to_owned();
            let matches = name == prefix || name.starts_with(&format!("{prefix}."));
            current = matches.then(|| {
                profiles.entry(name.clone()).or_insert_with(Vec::new);
                name
            });
        } else if let Some(name) = &current
            && !line.is_empty()
            && !line.starts_with('#')
        {
            profiles
                .entry(name.clone())
                .or_insert_with(Vec::new)
                .push(line.to_owned());
        }
    }
    profiles
}

/// `[<table>]` 中指定键的原始值。
fn table_fields(manifest: &str, table: &str, keys: &[&str]) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    let mut current = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            current = line.trim_matches(['[', ']']) == table;
        } else if current && let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if keys.contains(&key) {
                fields.insert(key.to_owned(), value.trim().to_owned());
            }
        }
    }
    fields
}

#[test]
fn toolchain_matches_the_root_workspace() {
    let Some(root) = repo_root() else {
        return;
    };
    assert_eq!(
        normalized(Path::new("rust-toolchain.toml")),
        normalized(&root.join("rust-toolchain.toml")),
        "templates/minimal-app/rust-toolchain.toml drifted from the root workspace"
    );
}

#[test]
fn package_fields_match_the_root_workspace() {
    let Some(root) = repo_root() else {
        return;
    };
    let keys = ["version", "edition", "license", "publish", "rust-version"];
    assert_eq!(
        table_fields(&normalized(Path::new("Cargo.toml")), "package", &keys),
        table_fields(
            &normalized(&root.join("Cargo.toml")),
            "workspace.package",
            &keys
        ),
        "templates/minimal-app package fields drifted from the root workspace"
    );
}

#[test]
fn dev_profiles_match_the_root_workspace() {
    let Some(root) = repo_root() else {
        return;
    };
    let template = normalized(Path::new("Cargo.toml"));
    let root_manifest = normalized(&root.join("Cargo.toml"));
    assert_eq!(
        profiles(&template, "dev"),
        profiles(&root_manifest, "dev"),
        "templates/minimal-app dev profiles drifted from the root workspace"
    );
}

#[test]
fn dev_ui_profile_matches_the_root_workspace() {
    let Some(root) = repo_root() else {
        return;
    };
    let template = normalized(Path::new("Cargo.toml"));
    let root_manifest = normalized(&root.join("Cargo.toml"));
    assert_eq!(
        profiles(&template, "dev-ui"),
        profiles(&root_manifest, "dev-ui"),
        "templates/minimal-app dev-ui profile drifted from the root workspace"
    );
}

#[test]
fn release_profile_matches_the_root_workspace() {
    let Some(root) = repo_root() else {
        return;
    };
    let template = normalized(Path::new("Cargo.toml"));
    let root_manifest = normalized(&root.join("Cargo.toml"));
    for family in ["release", "release-dist", "release-size", "release-abort"] {
        assert_eq!(
            profiles(&template, family),
            profiles(&root_manifest, family),
            "templates/minimal-app {family} profile drifted from the root workspace"
        );
    }
}

#[test]
fn profile_parser_covers_every_profile_table() {
    let manifest = "\
[profile.dev]
opt-level = 1

[profile.dev.build-override]
opt-level = 2

[profile.dev.package.\"*\"]
opt-level = 3

[profile.release]
opt-level = 3
lto = \"thin\"
";
    let dev = profiles(manifest, "dev");
    assert_eq!(dev["profile.dev"], vec!["opt-level = 1"]);
    assert_eq!(dev["profile.dev.build-override"], vec!["opt-level = 2"]);
    assert_eq!(dev["profile.dev.package.\"*\""], vec!["opt-level = 3"]);
    assert!(!dev.contains_key("profile.release"));

    let release = profiles(manifest, "release");
    assert_eq!(
        release["profile.release"],
        vec!["opt-level = 3", "lto = \"thin\""]
    );
    assert!(!release.contains_key("profile.dev"));
}

#[test]
fn table_field_parser_reads_the_requested_table_only() {
    let manifest = "\
[workspace.package]
version = \"0.1.0\"
edition = \"2024\"

[package]
name = \"minimal-app\"
version = \"9.9.9\"
";
    let fields = table_fields(
        manifest,
        "workspace.package",
        &["version", "edition", "name"],
    );
    assert_eq!(fields["version"], "\"0.1.0\"");
    assert_eq!(fields["edition"], "\"2024\"");
    assert!(!fields.contains_key("name"));
}

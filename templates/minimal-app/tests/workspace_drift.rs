//! 模板与根 workspace 的 drift 检查。
//!
//! 模板是独立 workspace；工具链、包元数据、基础 profile 与锁文件版本若静默分叉，
//! CI 的模板构建就会和根 workspace 验证不同的编译条件或依赖版本。模板被复制到
//! 仓库外时找不到根清单，检查直接跳过。

use std::collections::{BTreeMap, BTreeSet};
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

/// 解析清单里每个 `[<table>]` 下的非注释键值对行。
fn all_tables(manifest: &str) -> BTreeMap<String, Vec<String>> {
    let mut tables = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with("[[") && line.ends_with("]]") {
            current = None;
        } else if line.starts_with('[') && line.ends_with(']') {
            let name = line.trim_matches(['[', ']']).to_owned();
            tables.entry(name.clone()).or_insert_with(Vec::new);
            current = Some(name);
        } else if let Some(name) = &current
            && !line.is_empty()
            && !line.starts_with('#')
        {
            tables
                .entry(name.clone())
                .or_insert_with(Vec::new)
                .push(line.to_owned());
        }
    }
    tables
}

/// `[profile.<family>]` 及其所有子表的非注释行。
fn profiles(manifest: &str, family: &str) -> BTreeMap<String, Vec<String>> {
    let prefix = format!("profile.{family}");
    all_tables(manifest)
        .into_iter()
        .filter(|(name, _)| *name == prefix || name.starts_with(&format!("{prefix}.")))
        .collect()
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

/// 从 `Cargo.lock` 提取全部 `(name, version)` 包版本集合。
fn lockfile_packages(lock_text: &str) -> BTreeSet<(String, String)> {
    let mut packages = BTreeSet::new();
    let mut in_pkg = false;
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;

    let flush = |name: &mut Option<String>,
                 version: &mut Option<String>,
                 out: &mut BTreeSet<(String, String)>| {
        if let (Some(n), Some(v)) = (name.take(), version.take()) {
            out.insert((n, v));
        }
    };

    for line in lock_text.lines().map(str::trim) {
        if line == "[[package]]" {
            flush(&mut name, &mut version, &mut packages);
            in_pkg = true;
            continue;
        }
        if line.starts_with('[') {
            flush(&mut name, &mut version, &mut packages);
            in_pkg = false;
            continue;
        }
        if !in_pkg {
            continue;
        }
        if let Some(rest) = line.strip_prefix("name = ") {
            name = Some(rest.trim().trim_matches('"').to_owned());
        } else if let Some(rest) = line.strip_prefix("version = ") {
            version = Some(rest.trim().trim_matches('"').to_owned());
        }
    }
    flush(&mut name, &mut version, &mut packages);
    packages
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
    let template = all_tables(&normalized(Path::new("Cargo.toml")));
    let root_tables = all_tables(&normalized(&root.join("Cargo.toml")));
    for table in [
        "profile.dev",
        "profile.dev.build-override",
        "profile.dev.package.\"*\"",
    ] {
        assert!(
            template.contains_key(table),
            "templates/minimal-app missing [{table}]"
        );
        assert_eq!(
            template.get(table),
            root_tables.get(table),
            "templates/minimal-app [{table}] drifted from the root workspace"
        );
    }
}

#[test]
fn release_profile_matches_the_root_workspace() {
    let Some(root) = repo_root() else {
        return;
    };
    let template = all_tables(&normalized(Path::new("Cargo.toml")));
    let root_tables = all_tables(&normalized(&root.join("Cargo.toml")));
    for table in [
        "profile.release",
        "profile.release-dist",
        "profile.release-size",
        "profile.release-size.package.fearless_simd",
        "profile.release-abort",
    ] {
        assert!(
            template.contains_key(table),
            "templates/minimal-app missing [{table}]"
        );
        assert_eq!(
            template.get(table),
            root_tables.get(table),
            "templates/minimal-app [{table}] drifted from the root workspace"
        );
    }
}

#[test]
fn cargo_lock_versions_are_subset_of_root_workspace() {
    let Some(root) = repo_root() else {
        return;
    };
    let template_lock =
        fs::read_to_string(Path::new("Cargo.lock")).expect("read templates/minimal-app/Cargo.lock");
    let root_lock = fs::read_to_string(root.join("Cargo.lock")).expect("read root Cargo.lock");
    let root_pkgs = lockfile_packages(&root_lock);
    let template_pkgs = lockfile_packages(&template_lock);
    assert!(
        !root_pkgs.is_empty(),
        "root Cargo.lock parsed zero packages"
    );
    assert!(
        template_pkgs.iter().any(|(name, _)| name == "minimal-app") && template_pkgs.len() >= 2,
        "templates/minimal-app/Cargo.lock missing minimal-app or dependencies"
    );
    let drifted: Vec<(String, String)> = template_pkgs
        .into_iter()
        .filter(|(name, _)| name != "minimal-app")
        .filter(|pair| !root_pkgs.contains(pair))
        .collect();
    assert!(
        drifted.is_empty(),
        "templates/minimal-app/Cargo.lock drifted from root Cargo.lock: {drifted:?}"
    );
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

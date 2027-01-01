//! `zenui` 宿主机 CLI：浏览单源 `shadcn` 注册表、校验风格预设与执行 `zenui add` 源码拷贝。

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use zenui_cli::add::{AddOptions, add_components, format_cargo_dependency_hint};
use zenui_cli::manifest::RegistryManifest;

const USAGE: &str = "\
ZenUI 单源 shadcn 组件 CLI

用法：
  zenui list [--registry <dir>]
  zenui add <component>... [--style nova|vega|maia|lyra|mira|<path.css>] [--out <dir>] [--registry <dir>] [--dry-run] [--overwrite]
  zenui validate [--style all|nova|vega|maia|lyra|mira|<path.css>] [--registry <dir>]
  zenui help

说明：
  - `zenui add` 仅展开用户选中的唯一 1 套风格为普通 `recipe!(\"...\")` 源码，
    把组件写入本地（默认 `src/components/ui`），并在提示中只开启所需的最小 `zenui`
    无样式原语特性（`ui-*`），绝不引入 `zenui-shadcn` 或多余风格。";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("zenui: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        println!("{USAGE}");
        return Ok(());
    };
    match cmd {
        "help" | "-h" | "--help" => {
            println!("{USAGE}");
            Ok(())
        }
        "list" => cmd_list(&args[1..]),
        "add" => cmd_add(&args[1..]),
        "validate" => cmd_validate(&args[1..]),
        other => Err(format!("未知子命令 `{other}`；运行 `zenui help` 查看用法")),
    }
}

fn cmd_list(args: &[String]) -> Result<(), String> {
    let mut registry = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--registry" => {
                i += 1;
                registry = Some(PathBuf::from(
                    args.get(i).ok_or("--registry 需要指定目录路径")?,
                ));
            }
            other => return Err(format!("list 不支持参数 `{other}`")),
        }
        i += 1;
    }
    let registry_dir = resolve_registry_dir(registry)?;
    let manifest = RegistryManifest::load(&registry_dir)?;
    println!(
        "可用风格预设（默认 {}）：{}",
        manifest.default_style,
        manifest.styles.join(", ")
    );
    println!("可用组件（共 {} 个）：", manifest.components.len());
    for comp in &manifest.components {
        let kind = if comp.pure_structural {
            "pure-structural"
        } else {
            "ui-primitive"
        };
        let deps = if comp.shadcn_deps.is_empty() {
            String::new()
        } else {
            format!(" [deps: {}]", comp.shadcn_deps.join(", "))
        };
        println!(
            "  {:<15} ({:<15}) {}{deps}",
            comp.name, kind, comp.description
        );
    }
    Ok(())
}

fn cmd_add(args: &[String]) -> Result<(), String> {
    let mut style = "nova".to_owned();
    let mut out_dir = PathBuf::from("src/components/ui");
    let mut registry = None;
    let mut dry_run = false;
    let mut overwrite = false;
    let mut components = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--style" => {
                i += 1;
                style = args
                    .get(i)
                    .ok_or("--style 需要指定风格预设名或 .css 路径")?
                    .clone();
            }
            "--out" => {
                i += 1;
                out_dir = PathBuf::from(args.get(i).ok_or("--out 需要指定输出目录")?);
            }
            "--registry" => {
                i += 1;
                registry = Some(PathBuf::from(
                    args.get(i).ok_or("--registry 需要指定注册表目录")?,
                ));
            }
            "--dry-run" => dry_run = true,
            "--overwrite" => overwrite = true,
            flag if flag.starts_with('-') => {
                return Err(format!("add 不支持选项 `{flag}`"));
            }
            name => components.push(name.to_owned()),
        }
        i += 1;
    }

    let registry_dir = resolve_registry_dir(registry)?;
    let report = add_components(&AddOptions {
        registry_dir,
        out_dir,
        style,
        components,
        dry_run,
        overwrite,
        validate_css: true,
    })?;

    let prefix = if dry_run { "[dry-run] " } else { "" };
    println!(
        "{prefix}已按 `{}` 风格解析 {} 个组件：{}",
        report.style_name,
        report.resolved_components.len(),
        report.resolved_components.join(", ")
    );
    for path in &report.written_files {
        println!("  {prefix}write  {}", path.display());
    }
    for path in &report.skipped_files {
        println!(
            "  {prefix}skip   {}（已存在，传 --overwrite 可覆盖）",
            path.display()
        );
    }
    println!("  {prefix}mod    {}", report.mod_file.display());
    println!("\n最小 Cargo.toml 依赖（零 zenui-shadcn）：");
    println!("  {}", format_cargo_dependency_hint(&report.ui_features));
    Ok(())
}

fn cmd_validate(args: &[String]) -> Result<(), String> {
    let mut style = "all".to_owned();
    let mut registry = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--style" => {
                i += 1;
                style = args
                    .get(i)
                    .ok_or("--style 需要指定预设名、all 或 .css 路径")?
                    .clone();
            }
            "--registry" => {
                i += 1;
                registry = Some(PathBuf::from(
                    args.get(i).ok_or("--registry 需要指定注册表目录")?,
                ));
            }
            other => return Err(format!("validate 不支持参数 `{other}`")),
        }
        i += 1;
    }
    let registry_dir = resolve_registry_dir(registry)?;
    let manifest = RegistryManifest::load(&registry_dir)?;

    #[cfg(feature = "validate-css")]
    {
        let targets: Vec<String> = if style == "all" {
            manifest.styles.clone()
        } else {
            vec![style]
        };
        for target in targets {
            let map = zenui_cli::add::load_style_map(&manifest, &registry_dir, &target)?;
            let count = zenui_cli::validate::validate_and_resolve_all(&map)?;
            println!(
                "validate `{}`: {} 个 .cn-* 钩子全部通过 CURRENT + Resolve（light/dark/hc）",
                map.name, count
            );
        }
        Ok(())
    }
    #[cfg(not(feature = "validate-css"))]
    {
        let _ = (manifest, style);
        Err("validate 子命令需要启用 `validate-css` feature".to_owned())
    }
}

fn resolve_registry_dir(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(dir) = explicit {
        return Ok(dir);
    }
    let cwd_candidate = PathBuf::from("registry");
    if cwd_candidate.join("registry.json").is_file() {
        return Ok(cwd_candidate);
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(repo_root) = manifest_dir.parent().and_then(Path::parent) {
        let repo_registry = repo_root.join("registry");
        if repo_registry.join("registry.json").is_file() {
            return Ok(repo_registry);
        }
    }
    Err("未找到 `registry/registry.json`，请通过 `--registry <dir>` 指定路径".to_owned())
}

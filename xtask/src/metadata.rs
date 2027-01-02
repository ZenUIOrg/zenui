//! 读取工作区元数据。
//!
//! 命令绑定到构建本 xtask 的 workspace（`CARGO_MANIFEST_DIR`），而不是调用者的
//! 当前目录；从另一个 worktree 或主检出运行时，检查的仍是同一张依赖图。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 一个 workspace 成员及其声明的依赖与构建目标。
pub struct Package {
    pub name: String,
    pub dir: PathBuf,
    pub targets: Vec<Target>,
    pub features: BTreeMap<String, Vec<String>>,
    pub dependencies: Vec<Dependency>,
}

/// 一个 Cargo 构建目标；测试预算按 `name` 核对层分配，`kind` 区分目标类别。
pub struct Target {
    pub name: String,
    pub kind: Vec<String>,
}

/// 依赖类别；`kind` 在 Cargo 元数据里是 `null`、`"dev"` 或 `"build"`。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DepKind {
    Normal,
    Dev,
    Build,
}

impl DepKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "正常依赖",
            Self::Dev => "dev 依赖",
            Self::Build => "build 依赖",
        }
    }
}

/// 一条已解析的依赖声明。
pub struct Dependency {
    /// 依赖项在清单里的包名（不是可能存在的重命名）。
    pub name: String,
    /// 清单里通过 `package = "..."` 重命名后的依赖键；未重命名时为 `None`。
    pub rename: Option<String>,
    pub kind: DepKind,
    /// `Some("cfg(windows)")` 等目标条件；无条件是 `None`。
    pub target: Option<String>,
    /// 依赖是否指向本 workspace 的成员。
    pub workspace: bool,
    /// 声明启用的 feature。
    pub features: Vec<String>,
}

/// 工作区根、target 目录与全部成员。
pub struct Workspace {
    pub root: PathBuf,
    pub target_directory: PathBuf,
    pub packages: Vec<Package>,
}

impl Workspace {
    pub fn package(&self, name: &str) -> Option<&Package> {
        self.packages.iter().find(|package| package.name == name)
    }

    /// 把成员清单路径转成用于报告的仓库相对路径（使用 `/`）。
    pub fn display(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

/// SDK crate 的稳定集合；验证 crate 与 xtask 不参与生产文件预算。
/// `zenui-gpu`、`zenui-dx12`、`zenui-metal` 与 `zenui-vulkan` 同构纳入预算与文档检查约束。
pub const SDK_CRATES: [&str; 25] = [
    "zenui",
    "zenui-asset",
    "zenui-icons-lucide",
    "zenui-icons-lucide-catalog",
    "zenui-core",
    "zenui-css-ir",
    "zenui-css-value-parse",
    "zenui-css-parse",
    "zenui-css",
    "zenui-style",
    "zenui-tailwind",
    "zenui-presentation",
    "zenui-view",
    "zenui-runtime",
    "zenui-gpu",
    "zenui-dx12",
    "zenui-metal",
    "zenui-vulkan",
    "zenui-render",
    "zenui-host",
    "zenui-windows",
    "zenui-macro",
    "zenui-behavior",
    "zenui-ui",
    "zenui-shadcn",
];

pub fn is_sdk(name: &str) -> bool {
    SDK_CRATES.contains(&name)
}

pub fn load() -> Result<Workspace, String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--locked", "--format-version", "1", "--no-deps"])
        .arg("--manifest-path")
        .arg(&manifest)
        .output()
        .map_err(|error| format!("无法运行 cargo metadata：{error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("无法解析 cargo metadata 的输出：{error}"))?;

    let root = PathBuf::from(
        metadata["workspace_root"]
            .as_str()
            .ok_or("cargo metadata 缺少 workspace_root")?,
    );
    let target_directory = PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .ok_or("cargo metadata 缺少 target_directory")?,
    );
    let member_ids: HashSet<&str> = metadata["workspace_members"]
        .as_array()
        .ok_or("cargo metadata 缺少 workspace_members")?
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();

    let packages_json = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata 缺少 packages")?;
    let mut packages = Vec::new();
    let mut member_dirs = Vec::new();
    for package in packages_json {
        let id = package["id"].as_str().ok_or("成员缺少 id")?;
        if !member_ids.contains(id) {
            continue;
        }
        let name = package["name"]
            .as_str()
            .ok_or("成员缺少 package.name")?
            .to_owned();
        let manifest_path = package["manifest_path"]
            .as_str()
            .ok_or("成员缺少 package.manifest_path")?;
        let dir = Path::new(manifest_path)
            .parent()
            .ok_or("成员清单缺少所在目录")?
            .to_path_buf();
        member_dirs.push(canonical(&dir));
        let targets = package["targets"]
            .as_array()
            .ok_or("成员缺少 package.targets")?
            .iter()
            .map(|target| {
                Ok(Target {
                    name: target["name"].as_str().ok_or("目标缺少 name")?.to_owned(),
                    kind: target["kind"]
                        .as_array()
                        .ok_or("目标缺少 kind")?
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let features = package["features"]
            .as_object()
            .map(|table| {
                table
                    .iter()
                    .map(|(feature_name, values)| {
                        let activations = values
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(serde_json::Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default();
                        (feature_name.clone(), activations)
                    })
                    .collect()
            })
            .unwrap_or_default();
        packages.push(Package {
            name,
            dir,
            targets,
            features,
            dependencies: Vec::new(),
        });
    }

    // 依赖在第二轮解析：此时成员目录与名字集合已完整，可以区分内部与外部路径。
    let member_names: HashSet<String> = packages
        .iter()
        .map(|package| package.name.clone())
        .collect();
    for json in packages_json.iter().filter(|package| {
        package["id"]
            .as_str()
            .is_some_and(|id| member_ids.contains(id))
    }) {
        let package_name = json["name"].as_str().ok_or("成员缺少 name")?;
        let Some(package) = packages
            .iter_mut()
            .find(|package| package.name == package_name)
        else {
            continue;
        };
        let mut dependencies = Vec::new();
        for dependency in json["dependencies"]
            .as_array()
            .ok_or("成员缺少 dependencies")?
        {
            let name = dependency["name"]
                .as_str()
                .ok_or("依赖缺少 name")?
                .to_owned();
            let rename = dependency["rename"].as_str().map(str::to_owned);
            let kind = match dependency["kind"].as_str() {
                None => DepKind::Normal,
                Some("dev") => DepKind::Dev,
                Some("build") => DepKind::Build,
                Some(other) => return Err(format!("未知依赖类别 `{other}`")),
            };
            let target = dependency["target"].as_str().map(str::to_owned);
            let workspace = dependency["path"].as_str().is_some_and(|path| {
                member_dirs
                    .iter()
                    .any(|dir| *dir == canonical(Path::new(path)))
            }) || member_names.contains(&name);
            let features = dependency["features"]
                .as_array()
                .map(|features| {
                    features
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            dependencies.push(Dependency {
                name,
                rename,
                kind,
                target,
                workspace,
                features,
            });
        }
        package.dependencies = dependencies;
    }

    packages.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(Workspace {
        root,
        target_directory,
        packages,
    })
}

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

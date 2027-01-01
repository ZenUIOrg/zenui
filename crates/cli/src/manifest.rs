//! `registry/registry.json` 清单加载与组件依赖闭包求解。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

/// 单个 `shadcn` 组件在注册表中的规范元数据。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ComponentEntry {
    /// 组件规范名（kebab-case，例如 `"button-group"`）。
    pub name: String,
    /// Rust 模块文件名（snake_case，例如 `"button_group"`）。
    pub module: String,
    /// 相对 `registry/` 根的模板路径（例如 `"components/button_group.rs"`）。
    pub file: String,
    /// 生产路径直接依赖的兄弟 `shadcn` 组件名（不含单测引用）。
    #[serde(default)]
    pub shadcn_deps: Vec<String>,
    /// 拷贝模式（Mode B）所需的最小 `zenui` facade 无样式原语特性（例如 `["ui-button"]`）。
    #[serde(default)]
    pub ui_features: Vec<String>,
    /// 是否为纯结构皮肤部件（零 `zenui-ui`、零 `zenui-behavior` 依赖）。
    #[serde(default)]
    pub pure_structural: bool,
    /// 该组件模板引用的去重排序 `cn-*` 钩子名列表。
    #[serde(default)]
    pub hooks: Vec<String>,
    /// 一句话用途描述（供 `zenui list` 展示）。
    #[serde(default)]
    pub description: String,
}

/// 顶层 `registry/registry.json` 清单。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct RegistryManifest {
    /// 清单模式版本（当前固定为 `1`）。
    pub schema_version: u32,
    /// 托管模式（`crates/shadcn`）默认使用的风格预设名（`"nova"`）。
    pub default_style: String,
    /// 内建支持的风格预设名列表（`nova`/`vega`/`maia`/`lyra`/`mira`）。
    pub styles: Vec<String>,
    /// 相对 `registry/` 根的桌面适配规则文件路径（`"styles/zenui-adapt.toml"`）。
    pub adapt_file: String,
    /// 全部已登记组件条目。
    pub components: Vec<ComponentEntry>,
}

/// `resolve_closure` 的拓扑展开结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSelection {
    /// 按依赖先于调用方的确定性顺序排列的完整组件列表。
    pub components: Vec<ComponentEntry>,
    /// 拷贝模式所需的去重排序最小 `zenui` Cargo 特性集合（不含任何 `shadcn-*`）。
    pub ui_features: Vec<String>,
}

impl RegistryManifest {
    /// 从 `registry_dir/registry.json` 加载并基础校验清单。
    ///
    /// # Errors
    ///
    /// 读取失败、JSON 解析失败、schema 版本不受支持、存在重复组件名/模块名或未知依赖时返回错误。
    pub fn load(registry_dir: &Path) -> Result<Self, String> {
        let path = registry_dir.join("registry.json");
        let raw = fs::read_to_string(&path)
            .map_err(|err| format!("无法读取注册表清单 {}：{err}", path.display()))?;
        let manifest: Self = serde_json::from_str(&raw)
            .map_err(|err| format!("无法解析注册表清单 {}：{err}", path.display()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// 校验清单内部一致性（版本号、安全路径与标识符约束、唯一名、无悬空依赖、无环）。
    ///
    /// # Errors
    ///
    /// 清单结构不合法、字段包含路径遍历/非法标识符或组件依赖图包含环时返回错误。
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err(format!(
                "不支持的注册表清单 schema_version={}（仅支持 1）",
                self.schema_version
            ));
        }
        if self.styles.is_empty() {
            return Err("注册表清单 styles 不能为空".to_owned());
        }
        let mut seen_styles = BTreeSet::new();
        for style in &self.styles {
            if !is_safe_kebab_slug(style) {
                return Err(format!(
                    "注册表风格名 `{style}` 非法（仅允许小写 `[a-z0-9-]` 且首字符为字母或数字）"
                ));
            }
            if !seen_styles.insert(style.as_str()) {
                return Err(format!("注册表包含重复风格名 `{style}`"));
            }
        }
        if !seen_styles.contains(self.default_style.as_str()) {
            return Err(format!(
                "注册表 default_style `{}` 未登记在 styles 列表中",
                self.default_style
            ));
        }
        if !is_safe_relative_path(&self.adapt_file) {
            return Err(format!(
                "注册表 adapt_file `{}` 必须是无 `..` 与盘符的安全相对路径",
                self.adapt_file
            ));
        }

        let mut by_name = BTreeMap::new();
        let mut by_module = BTreeSet::new();
        for entry in &self.components {
            if entry.name.is_empty() || entry.module.is_empty() {
                return Err("注册表组件条目缺少 name 或 module".to_owned());
            }
            if !is_safe_kebab_slug(&entry.name) {
                return Err(format!(
                    "注册表组件名 `{}` 非法（仅允许小写 `[a-z0-9-]` 且首字符为字母或数字）",
                    entry.name
                ));
            }
            if !is_valid_rust_module_ident(&entry.module) {
                return Err(format!(
                    "注册表组件 `{}` 的 module `{}` 不是合法的 ASCII Rust 模块标识符",
                    entry.name, entry.module
                ));
            }
            if !is_safe_relative_path(&entry.file) {
                return Err(format!(
                    "注册表组件 `{}` 的模板路径 `{}` 必须是无 `..` 与盘符的安全相对路径",
                    entry.name, entry.file
                ));
            }
            if by_name.insert(entry.name.as_str(), entry).is_some() {
                return Err(format!("注册表包含重复组件名 `{}`", entry.name));
            }
            if !by_module.insert(entry.module.as_str()) {
                return Err(format!("注册表包含重复模块名 `{}`", entry.module));
            }
            if entry.pure_structural && !entry.ui_features.is_empty() {
                return Err(format!(
                    "纯结构组件 `{}` 不得声明 ui_features（实际：{:?}）",
                    entry.name, entry.ui_features
                ));
            }
        }
        for entry in &self.components {
            for dep in &entry.shadcn_deps {
                if !by_name.contains_key(dep.as_str()) {
                    return Err(format!(
                        "组件 `{}` 引用了未登记的 shadcn_deps `{dep}`",
                        entry.name
                    ));
                }
            }
        }
        let all_names: Vec<String> = self.components.iter().map(|c| c.name.clone()).collect();
        let _ = self.resolve_closure(&all_names)?;
        Ok(())
    }

    /// 按规范名（自动归一化大小写与下划线→连字符）查找组件条目。
    #[must_use]
    pub fn find(&self, raw_name: &str) -> Option<&ComponentEntry> {
        let normalized = normalize_component_name(raw_name);
        self.components
            .iter()
            .find(|entry| entry.name == normalized || entry.module == raw_name)
    }

    /// 解析用户请求的组件集合及其传递 `shadcn_deps` 闭包（环检测 + 确定性拓扑序）。
    ///
    /// # Errors
    ///
    /// 请求为空、命中未知组件名或依赖图存在环时返回错误。
    pub fn resolve_closure(&self, requested: &[String]) -> Result<ResolvedSelection, String> {
        if requested.is_empty() {
            return Err("至少需要指定一个组件名（可用 `zenui list` 查看全部组件）".to_owned());
        }
        let mut ordered = Vec::new();
        let mut visited = BTreeSet::new();
        let mut visiting = BTreeSet::new();

        for raw in requested {
            let entry = self.find(raw).ok_or_else(|| {
                format!(
                    "未知组件 `{raw}`；可用组件：{}",
                    self.components
                        .iter()
                        .map(|c| c.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })?;
            self.visit_component(entry, &mut visiting, &mut visited, &mut ordered)?;
        }

        let mut ui_features = BTreeSet::new();
        for comp in &ordered {
            for feat in &comp.ui_features {
                ui_features.insert(feat.clone());
            }
        }

        Ok(ResolvedSelection {
            components: ordered,
            ui_features: ui_features.into_iter().collect(),
        })
    }

    fn visit_component<'a>(
        &'a self,
        entry: &'a ComponentEntry,
        visiting: &mut BTreeSet<&'a str>,
        visited: &mut BTreeSet<&'a str>,
        ordered: &mut Vec<ComponentEntry>,
    ) -> Result<(), String> {
        if visited.contains(entry.name.as_str()) {
            return Ok(());
        }
        if !visiting.insert(entry.name.as_str()) {
            return Err(format!("注册表组件依赖图存在环，涉及 `{}`", entry.name));
        }
        for dep_name in &entry.shadcn_deps {
            let dep = self
                .find(dep_name)
                .ok_or_else(|| format!("组件 `{}` 依赖未知组件 `{dep_name}`", entry.name))?;
            self.visit_component(dep, visiting, visited, ordered)?;
        }
        visiting.remove(entry.name.as_str());
        visited.insert(entry.name.as_str());
        ordered.push(entry.clone());
        Ok(())
    }

    /// 返回所有内建风格预设的 CSS 文件路径。
    #[must_use]
    pub fn style_css_path(&self, registry_dir: &Path, style: &str) -> PathBuf {
        registry_dir
            .join("styles")
            .join(format!("style-{style}.css"))
    }

    /// 返回桌面适配规则 TOML 路径。
    #[must_use]
    pub fn adapt_path(&self, registry_dir: &Path) -> PathBuf {
        registry_dir.join(&self.adapt_file)
    }

    /// 返回全部组件引用的完整 `cn-*` 钩子集合。
    #[must_use]
    pub fn all_hooks(&self) -> BTreeSet<String> {
        let mut hooks = BTreeSet::new();
        for comp in &self.components {
            for hook in &comp.hooks {
                hooks.insert(hook.clone());
            }
        }
        hooks
    }
}

/// 归一化组件名称为小写 kebab-case。
#[must_use]
pub fn normalize_component_name(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace('_', "-")
}

fn is_safe_kebab_slug(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn is_safe_relative_path(raw: &str) -> bool {
    if raw.is_empty() || raw.contains('\\') || raw.contains('\0') {
        return false;
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return false;
    }
    let mut count = 0usize;
    for comp in path.components() {
        match comp {
            Component::Normal(_) => count += 1,
            _ => return false,
        }
    }
    count > 0
}

fn is_valid_rust_module_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || s == "_" {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0] == b'_') {
        return false;
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
    {
        return false;
    }
    !matches!(
        s,
        "abstract"
            | "as"
            | "async"
            | "await"
            | "become"
            | "box"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "do"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "final"
            | "fn"
            | "for"
            | "gen"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "macro"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "override"
            | "priv"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "try"
            | "type"
            | "typeof"
            | "unsafe"
            | "unsized"
            | "use"
            | "virtual"
            | "where"
            | "while"
            | "yield"
    )
}

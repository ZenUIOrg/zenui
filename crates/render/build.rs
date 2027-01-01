//! 从单源数据表 `data/lucide.tsv` 生成 `BuiltinIcon` 枚举，并在构建期将框架内置
//! preflight / intrinsic / fallback `@keyframes` 样式表经 `CapabilityMatrix::CURRENT`
//! 预编译为确定性类型化静态 IR（`StaticSheet`），使运行期 `zenui-render` 零样式表解析器依赖。

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

mod builtin_css_sources {
    include!("src/scene/builtin_css_sources.rs");
}

struct IconRow<'a> {
    name: &'a str,
    source: &'a str,
    variant: String,
    directional: bool,
    paths: &'a str,
}

fn kebab_to_pascal(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for part in name.split('-') {
        assert!(
            !part.is_empty(),
            "lucide.tsv icon name `{name}` must not have empty segments"
        );
        let mut chars = part.chars();
        let first = chars.next().expect("non-empty segment");
        out.push(first.to_ascii_uppercase());
        out.extend(chars);
    }
    assert!(
        out.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_'),
        "lucide.tsv icon name `{name}` must produce a valid Rust identifier"
    );
    out
}

fn main() {
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    if env::var_os("CARGO_FEATURE_BUILTIN_ICONS").is_some() {
        generate_lucide_builtins(&out_dir);
    }
    compile_builtin_css_blobs(&out_dir);
}

fn generate_lucide_builtins(out_dir: &Path) {
    println!("cargo:rerun-if-changed=data/lucide.tsv");

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let tsv_path = manifest_dir.join("data").join("lucide.tsv");
    let raw = fs::read_to_string(&tsv_path).expect("read crates/render/data/lucide.tsv");

    let mut rows = Vec::new();
    let mut seen_names = BTreeSet::new();
    let mut seen_variants = BTreeSet::new();
    let mut prev_name: Option<&str> = None;

    for (line_no, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        assert_eq!(
            cols.len(),
            4,
            "data/lucide.tsv:{}: expected 4 tab-separated columns (name, source, directional, paths)",
            line_no + 1
        );
        let (name, source, dir_str, paths) = (cols[0], cols[1], cols[2], cols[3]);
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "data/lucide.tsv:{}: invalid kebab-case icon name `{name}`",
            line_no + 1
        );
        assert!(
            !source.is_empty()
                && source
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "data/lucide.tsv:{}: invalid Lucide source icon name `{source}`",
            line_no + 1
        );
        if let Some(prev) = prev_name {
            assert!(
                prev < name,
                "data/lucide.tsv:{}: icon names must stay strictly sorted: `{prev}` >= `{name}`",
                line_no + 1
            );
        }
        prev_name = Some(name);
        assert!(
            seen_names.insert(name),
            "data/lucide.tsv:{}: duplicate icon name `{name}`",
            line_no + 1
        );
        let directional = match dir_str {
            "true" => true,
            "false" => false,
            other => panic!(
                "data/lucide.tsv:{}: directional must be `true` or `false`, got `{other}`",
                line_no + 1
            ),
        };
        assert!(
            !paths.is_empty() && paths.split('|').all(|p| !p.trim().is_empty()),
            "data/lucide.tsv:{}: empty SVG path for `{name}`",
            line_no + 1
        );
        let variant = kebab_to_pascal(name);
        assert!(
            seen_variants.insert(variant.clone()),
            "data/lucide.tsv:{}: duplicate variant `{variant}` for `{name}`",
            line_no + 1
        );
        rows.push(IconRow {
            name,
            source,
            variant,
            directional,
            paths,
        });
    }

    assert!(!rows.is_empty(), "data/lucide.tsv must not be empty");

    let mut code = String::with_capacity(rows.len() * 180);
    writeln!(
        code,
        "/// `view!` 的 `<icon name=\"…\">` 可以选择的内建 Lucide 24×24 矢量字形。"
    )
    .unwrap();
    writeln!(code, "///").unwrap();
    writeln!(
        code,
        "/// 全部变体由 `crates/render/data/lucide.tsv`（钉住官方 `lucide@0.474.0`，ISC 许可）"
    )
    .unwrap();
    writeln!(
        code,
        "/// 在编译期单源生成；名称区分大小写，采用 Lucide kebab-case 约定。"
    )
    .unwrap();
    writeln!(
        code,
        "/// 应用可以用 [`IconRegistry`](super::IconRegistry) 以同名条目替换任一字形。"
    )
    .unwrap();
    writeln!(code, "#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]").unwrap();
    writeln!(code, "#[repr(usize)]").unwrap();
    writeln!(code, "pub enum BuiltinIcon {{").unwrap();
    for row in &rows {
        writeln!(code, "    /// `{}`（Lucide `{}`）。", row.name, row.source).unwrap();
        writeln!(code, "    {},", row.variant).unwrap();
    }
    writeln!(code, "}}\n").unwrap();

    writeln!(code, "const BUILTIN_COUNT: usize = {};\n", rows.len()).unwrap();

    writeln!(code, "const RAW_PATHS: [&str; BUILTIN_COUNT] = [").unwrap();
    for row in &rows {
        writeln!(code, "    {:?},", row.paths).unwrap();
    }
    writeln!(code, "];\n").unwrap();

    writeln!(code, "impl BuiltinIcon {{").unwrap();
    writeln!(code, "    /// 全部内建字形，按字典序排列。").unwrap();
    writeln!(code, "    pub const ALL: &[Self] = &[").unwrap();
    for row in &rows {
        writeln!(code, "        Self::{},", row.variant).unwrap();
    }
    writeln!(code, "    ];\n").unwrap();

    writeln!(code, "    /// 按 canonical 名称查找内建字形；区分大小写。").unwrap();
    writeln!(code, "    pub fn from_name(name: &str) -> Option<Self> {{").unwrap();
    writeln!(code, "        match name {{").unwrap();
    for row in &rows {
        writeln!(
            code,
            "            {:?} => Some(Self::{}),",
            row.name, row.variant
        )
        .unwrap();
    }
    writeln!(code, "            _ => None,").unwrap();
    writeln!(code, "        }}").unwrap();
    writeln!(code, "    }}\n").unwrap();

    writeln!(code, "    /// canonical 名称。").unwrap();
    writeln!(code, "    pub const fn name(self) -> &'static str {{").unwrap();
    writeln!(code, "        match self {{").unwrap();
    for row in &rows {
        writeln!(code, "            Self::{} => {:?},", row.variant, row.name).unwrap();
    }
    writeln!(code, "        }}").unwrap();
    writeln!(code, "    }}\n").unwrap();

    writeln!(
        code,
        "    /// 字形是否表达行内方向；在 RTL 中可配合 `rtl:-scale-x-100` 水平镜像。"
    )
    .unwrap();
    writeln!(code, "    ///").unwrap();
    writeln!(
        code,
        "    /// 镜像仍是显式 opt-in：标记本身不按名称自动推断，组件按语义决定是否翻转。"
    )
    .unwrap();
    writeln!(code, "    pub const fn is_directional(self) -> bool {{").unwrap();
    let dir_variants: Vec<&str> = rows
        .iter()
        .filter(|r| r.directional)
        .map(|r| r.variant.as_str())
        .collect();
    if dir_variants.is_empty() {
        writeln!(code, "        false").unwrap();
    } else {
        writeln!(code, "        matches!(").unwrap();
        writeln!(code, "            self,").unwrap();
        for (i, v) in dir_variants.iter().enumerate() {
            if i == 0 {
                writeln!(code, "            Self::{v}").unwrap();
            } else {
                writeln!(code, "                | Self::{v}").unwrap();
            }
        }
        writeln!(code, "        )").unwrap();
    }
    writeln!(code, "    }}").unwrap();
    writeln!(code, "}}").unwrap();

    fs::write(out_dir.join("lucide_builtins.rs"), code).expect("write lucide_builtins.rs");
}

fn compile_builtin_css_blobs(out_dir: &Path) {
    println!("cargo:rerun-if-changed=src/scene/builtin_css_sources.rs");
    let matrix = zenui_style::cascade::CapabilityMatrix::CURRENT;
    let include_motion = env::var_os("CARGO_FEATURE_MOTION").is_some();
    for (file_name, css_src, enabled) in [
        (
            "preflight_base.rs",
            builtin_css_sources::PREFLIGHT_BASE_CSS,
            true,
        ),
        (
            "intrinsic_components.rs",
            builtin_css_sources::INTRINSIC_COMPONENTS_CSS,
            true,
        ),
        (
            "builtin_fallback_keyframes.rs",
            builtin_css_sources::BUILTIN_FALLBACK_KEYFRAMES_CSS,
            include_motion,
        ),
    ] {
        if !enabled {
            continue;
        }
        let sheet = zenui_style::cascade::CompiledSheet::parse_css(css_src, matrix)
            .unwrap_or_else(|err| {
                panic!("built-in CSS `{file_name}` must compile under CURRENT: {err}")
            })
            .without_supports_conditions()
            .unwrap_or_else(|err| {
                panic!("built-in CSS `{file_name}` must strip @supports under CURRENT: {err}")
            });
        let ir_expr = zenui_style::cascade::emit_static_sheet_rust(&sheet)
            .unwrap_or_else(|err| panic!("emit static IR for `{file_name}`: {err}"));
        let generated =
            format!("{{\n    use zenui_style::cascade::static_ir as __z;\n    {ir_expr}\n}}\n");
        fs::write(out_dir.join(file_name), generated)
            .unwrap_or_else(|err| panic!("write `{file_name}`: {err}"));
    }
}

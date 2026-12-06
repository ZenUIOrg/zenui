//! 顺序表、主题表、preflight 与参考向量的读取。
//!
//! 表是仓库里的 TSV 文本，由 `data/extract_tables.py` 从钉住的 Tailwind 源码
//! 生成；每张表的表头记录 commit、源文件与 sha256。这里只在首次使用时解析一次，
//! 之后返回 `'static` 切片。表是构建输入，格式错误只会来自仓库内的损坏，
//! 解析失败直接 panic 并指出文件名与行号；内部不变量由本模块的测试守住。

/// 数据对应的 Tailwind 版本。
pub const TAILWIND_VERSION: &str = "4.3.5";

/// 数据对应的 `tailwindlabs/tailwindcss` commit。
pub const TAILWIND_COMMIT: &str = "30cfc528020405fb69c28d3904758c3cb0e4fd96";

const PROPERTY_ORDER: &str = include_str!("../data/property-order.tsv");
const VARIANT_ORDER: &str = include_str!("../data/variant-order.tsv");
const VARIANT_COMPARE: &str = include_str!("../data/variant-compare.tsv");
const RULE_SORT: &str = include_str!("../data/rule-sort.tsv");
const NATURAL_COMPARE: &str = include_str!("../data/natural-compare.tsv");
const BREAKPOINT_COMPARE: &str = include_str!("../data/breakpoint-compare.tsv");
const NATURAL_COMPARE_VECTORS: &str = include_str!("../data/natural-compare-vectors.tsv");
const CLASS_ORDER_VECTORS: &str = include_str!("../data/class-order-vectors.tsv");
const THEME: &str = include_str!("../data/theme.tsv");
const PREFLIGHT: &str = include_str!("../data/preflight.tsv");

/// 一张解析后的表：列名与行。
struct Table {
    columns: Vec<&'static str>,
    rows: Vec<Vec<&'static str>>,
}

impl Table {
    fn parse(name: &str, source: &'static str) -> Self {
        let mut columns = Vec::new();
        let mut rows = Vec::new();
        for (number, line) in source.lines().enumerate() {
            let malformed = |reason: &str| -> ! {
                panic!("data/{name} 第 {} 行格式错误：{reason}", number + 1)
            };
            if let Some(rest) = line.strip_prefix("# ") {
                let Some((key, value)) = rest.split_once(": ") else {
                    malformed("表头缺少 `: `");
                };
                if key == "columns" {
                    columns = value.split('\t').collect();
                }
                continue;
            }
            if line.is_empty() {
                continue;
            }
            let row: Vec<&'static str> = line.split('\t').collect();
            if row.len() != columns.len() {
                malformed("列数与 columns 表头不一致");
            }
            rows.push(row);
        }
        if columns.is_empty() {
            panic!("data/{name} 缺少 columns 表头");
        }
        Self { columns, rows }
    }

    fn column(&self, name: &str, column: &str) -> usize {
        self.columns
            .iter()
            .position(|found| *found == column)
            .unwrap_or_else(|| panic!("data/{name} 缺少列 `{column}`"))
    }

    fn rows(&self) -> &[Vec<&'static str>] {
        &self.rows
    }

    fn cell(&self, name: &str, row: &[&'static str], column: &str) -> &'static str {
        row[self.column(name, column)]
    }

    fn number(&self, name: &str, row: &[&'static str], column: &str) -> u32 {
        self.cell(name, row, column)
            .parse()
            .unwrap_or_else(|_| panic!("data/{name} 的 `{column}` 列不是数字"))
    }
}

fn optional(value: &'static str) -> Option<&'static str> {
    if value == "-" { None } else { Some(value) }
}

/// `property-order.ts`：Tailwind 的全局属性顺序。
pub mod property_order {
    use super::{PROPERTY_ORDER, Table};
    use std::collections::HashMap;
    use std::sync::OnceLock;

    struct Order {
        names: Vec<&'static str>,
        lines: Vec<u32>,
        index: HashMap<&'static str, u16>,
    }

    fn order() -> &'static Order {
        static ORDER: OnceLock<Order> = OnceLock::new();
        ORDER.get_or_init(|| {
            let name = "property-order.tsv";
            let table = Table::parse(name, PROPERTY_ORDER);
            let mut names = Vec::new();
            let mut lines = Vec::new();
            let mut index = HashMap::new();
            for row in table.rows() {
                let position = table.number(name, row, "index") as u16;
                let property = table.cell(name, row, "property");
                index.insert(property, position);
                names.push(property);
                lines.push(table.number(name, row, "line"));
            }
            Order {
                names,
                lines,
                index,
            }
        })
    }

    /// 属性名，按 Tailwind 的全局顺序。
    pub fn properties() -> &'static [&'static str] {
        &order().names
    }

    /// 属性在全局顺序里的序号；不在表里的属性没有序号。
    pub fn index_of(property: &str) -> Option<u16> {
        order().index.get(property).copied()
    }

    /// 表里的属性数。
    pub fn len() -> usize {
        order().names.len()
    }

    /// 表是否为空。
    pub fn is_empty() -> bool {
        order().names.is_empty()
    }

    /// 某个序号在钉住源码里的行号。
    pub fn source_line(index: usize) -> Option<u32> {
        order().lines.get(index).copied()
    }
}

/// `variants.ts`：变体的注册顺序。
pub mod variant_order {
    use super::{Table, VARIANT_ORDER};
    use std::collections::HashMap;
    use std::sync::OnceLock;

    /// 变体的注册种类。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum VariantKind {
        /// 固定选择器的变体。
        Static,
        /// 带值的变体。
        Functional,
        /// 组合另一个变体的变体。
        Compound,
    }

    /// 一个已注册的变体。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Variant {
        /// 注册顺序；同一断点或容器组里的变体共享一个序号。
        pub order: u16,
        /// 注册种类。
        pub kind: VariantKind,
        /// 变体根名；`@theme(--breakpoint)` 表示名字来自主题键的断点变体。
        pub name: &'static str,
        /// 注册语句在钉住源码里的行号。
        pub line: u32,
        /// 所属的断点或容器组（组内首个功能变体的名字）。
        pub group: Option<&'static str>,
        /// 组内比较函数读取的主题命名空间。
        pub theme: Option<&'static str>,
    }

    struct Registry {
        variants: Vec<Variant>,
        index: HashMap<&'static str, usize>,
    }

    fn registry() -> &'static Registry {
        static REGISTRY: OnceLock<Registry> = OnceLock::new();
        REGISTRY.get_or_init(|| {
            let name = "variant-order.tsv";
            let table = Table::parse(name, VARIANT_ORDER);
            let mut variants = Vec::new();
            let mut index = HashMap::new();
            for row in table.rows() {
                let kind = match table.cell(name, row, "kind") {
                    "static" => VariantKind::Static,
                    "functional" => VariantKind::Functional,
                    "compound" => VariantKind::Compound,
                    other => panic!("data/{name} 的 kind 列出现未知值 `{other}`"),
                };
                let variant_name = table.cell(name, row, "name");
                index.insert(variant_name, variants.len());
                variants.push(Variant {
                    order: table.number(name, row, "order") as u16,
                    kind,
                    name: variant_name,
                    line: table.number(name, row, "line"),
                    group: super::optional(table.cell(name, row, "group")),
                    theme: super::optional(table.cell(name, row, "theme")),
                });
            }
            Registry { variants, index }
        })
    }

    /// 全部变体，按注册顺序。
    pub fn variants() -> &'static [Variant] {
        &registry().variants
    }

    /// 按根名查变体。
    pub fn get(name: &str) -> Option<&'static Variant> {
        registry()
            .index
            .get(name)
            .map(|position| &registry().variants[*position])
    }
}

/// 比较器与排序键的判定顺序：`Variants.compare`、`getVariantOrder`、
/// `getPropertySort`、`astNodes.sort` 与两个 compare 工具。
pub mod sort_keys {
    use super::{BREAKPOINT_COMPARE, NATURAL_COMPARE, RULE_SORT, Table, VARIANT_COMPARE};
    use std::sync::OnceLock;

    /// 一条判定键。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct SortKey {
        /// 在所属 scope 内的判定顺序，从 1 开始。
        pub step: u16,
        /// 所属的比较器或排序阶段。
        pub scope: &'static str,
        /// 判定键的名字。
        pub key: &'static str,
        /// 钉住源码里的文件。
        pub file: &'static str,
        /// 锚点在钉住源码里的行号。
        pub line: u32,
        /// 源码里唯一出现的片段。
        pub anchor: &'static str,
    }

    fn keys() -> &'static [SortKey] {
        static KEYS: OnceLock<Vec<SortKey>> = OnceLock::new();
        KEYS.get_or_init(|| {
            let mut keys = Vec::new();
            for (name, source) in [
                ("variant-compare.tsv", VARIANT_COMPARE),
                ("rule-sort.tsv", RULE_SORT),
                ("natural-compare.tsv", NATURAL_COMPARE),
                ("breakpoint-compare.tsv", BREAKPOINT_COMPARE),
            ] {
                let table = Table::parse(name, source);
                for row in table.rows() {
                    keys.push(SortKey {
                        step: table.number(name, row, "step") as u16,
                        scope: table.cell(name, row, "scope"),
                        key: table.cell(name, row, "key"),
                        file: table.cell(name, row, "file"),
                        line: table.number(name, row, "line"),
                        anchor: table.cell(name, row, "anchor"),
                    });
                }
            }
            keys
        })
    }

    /// 全部判定键，按表与 step 排列。
    pub fn all() -> &'static [SortKey] {
        keys()
    }

    /// 某个 scope 的判定键，按判定顺序。
    pub fn scope(scope: &str) -> impl Iterator<Item = &'static SortKey> {
        keys().iter().filter(move |key| key.scope == scope)
    }
}

/// `theme.css`：默认主题的自定义属性。
pub mod theme {
    use super::{THEME, Table};
    use std::collections::HashMap;
    use std::sync::OnceLock;

    /// 一个主题变量。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ThemeVariable {
        /// 所在 `@theme` 块的参数：`default` 或 `default inline reference`。
        pub block: &'static str,
        /// 变量名，含 `--` 前缀。
        pub name: &'static str,
        /// 声明值。
        pub value: &'static str,
        /// 声明在钉住源码里的行号。
        pub line: u32,
    }

    struct Theme {
        variables: Vec<ThemeVariable>,
        index: HashMap<&'static str, usize>,
    }

    fn theme() -> &'static Theme {
        static THEME_DATA: OnceLock<Theme> = OnceLock::new();
        THEME_DATA.get_or_init(|| {
            let name = "theme.tsv";
            let table = Table::parse(name, THEME);
            let mut variables = Vec::new();
            let mut index = HashMap::new();
            for row in table.rows() {
                let variable = ThemeVariable {
                    block: table.cell(name, row, "block"),
                    name: table.cell(name, row, "name"),
                    value: table.cell(name, row, "value"),
                    line: table.number(name, row, "line"),
                };
                index.insert(variable.name, variables.len());
                variables.push(variable);
            }
            Theme { variables, index }
        })
    }

    /// 全部主题变量，按源码顺序。
    pub fn variables() -> &'static [ThemeVariable] {
        &theme().variables
    }

    /// 按名字查主题变量。
    pub fn get(name: &str) -> Option<&'static ThemeVariable> {
        theme()
            .index
            .get(name)
            .map(|position| &theme().variables[*position])
    }

    /// 某个命名空间里的变量：`--color` 匹配 `--color-red-500` 与 `--color` 本身。
    pub fn namespace(prefix: &str) -> impl Iterator<Item = &'static ThemeVariable> {
        theme().variables.iter().filter(move |variable| {
            variable.name == prefix
                || variable
                    .name
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('-'))
        })
    }
}

/// `preflight.css`：base 层的声明与 ZenUI 采用的子集。
pub mod preflight {
    use super::{PREFLIGHT, Table};
    use std::sync::OnceLock;

    /// 一条 preflight 声明。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Declaration {
        /// 声明所在规则的选择器。
        pub selector: &'static str,
        /// 属性名。
        pub property: &'static str,
        /// 声明值。
        pub value: &'static str,
        /// 声明在钉住源码里的行号。
        pub line: u32,
        /// ZenUI 是否采用它作为 base 原点。
        pub adopted: bool,
    }

    fn declarations() -> &'static [Declaration] {
        static DECLARATIONS: OnceLock<Vec<Declaration>> = OnceLock::new();
        DECLARATIONS.get_or_init(|| {
            let name = "preflight.tsv";
            let table = Table::parse(name, PREFLIGHT);
            table
                .rows()
                .iter()
                .map(|row| Declaration {
                    selector: table.cell(name, row, "selector"),
                    property: table.cell(name, row, "property"),
                    value: table.cell(name, row, "value"),
                    line: table.number(name, row, "line"),
                    adopted: table.cell(name, row, "adopted") == "1",
                })
                .collect()
        })
    }

    /// 全部 preflight 声明，按源码顺序。
    pub fn all() -> &'static [Declaration] {
        declarations()
    }

    /// ZenUI 采用的子集。
    pub fn adopted() -> impl Iterator<Item = &'static Declaration> {
        declarations()
            .iter()
            .filter(|declaration| declaration.adopted)
    }
}

/// Tailwind 自带测试里的参考向量。
pub mod vectors {
    use super::{CLASS_ORDER_VECTORS, NATURAL_COMPARE_VECTORS, Table};
    use std::sync::OnceLock;

    /// 自然比较 `utils/compare.ts` 的一条向量。
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum NaturalCompare {
        /// 一对输入与 `Math.sign(compare(a, b))`。
        Pair {
            /// 左侧输入。
            a: &'static str,
            /// 右侧输入。
            b: &'static str,
            /// 期望的符号：-1、0 或 1。
            expected: i8,
        },
        /// 一组输入与排序后的结果。
        Sort {
            /// 输入。
            input: Vec<&'static str>,
            /// 排序后的结果。
            sorted: Vec<&'static str>,
        },
    }

    /// `getClassOrder` 的一条向量；设计系统用 `sort.test.ts` 里的自定义主题。
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ClassOrder {
        /// 输入的 class 串。
        pub input: Vec<&'static str>,
        /// 期望的顺序。
        pub expected: Vec<&'static str>,
    }

    fn split(value: &'static str) -> Vec<&'static str> {
        value.split(',').collect()
    }

    /// `utils/compare.test.ts` 的全部向量。
    pub fn natural_compare() -> &'static [NaturalCompare] {
        static VECTORS: OnceLock<Vec<NaturalCompare>> = OnceLock::new();
        VECTORS.get_or_init(|| {
            let name = "natural-compare-vectors.tsv";
            let table = Table::parse(name, NATURAL_COMPARE_VECTORS);
            table
                .rows()
                .iter()
                .map(|row| match table.cell(name, row, "kind") {
                    "pair" => NaturalCompare::Pair {
                        a: table.cell(name, row, "a"),
                        b: table.cell(name, row, "b"),
                        expected: table
                            .cell(name, row, "expected")
                            .parse()
                            .unwrap_or_else(|_| panic!("data/{name} 的 expected 列不是 -1/0/1")),
                    },
                    "sort" => NaturalCompare::Sort {
                        input: split(table.cell(name, row, "a")),
                        sorted: split(table.cell(name, row, "b")),
                    },
                    other => panic!("data/{name} 的 kind 列出现未知值 `{other}`"),
                })
                .collect()
        })
    }

    /// `sort.test.ts` 的全部 `getClassOrder` 向量。
    pub fn class_order() -> &'static [ClassOrder] {
        static VECTORS: OnceLock<Vec<ClassOrder>> = OnceLock::new();
        VECTORS.get_or_init(|| {
            let name = "class-order-vectors.tsv";
            let table = Table::parse(name, CLASS_ORDER_VECTORS);
            table
                .rows()
                .iter()
                .map(|row| ClassOrder {
                    input: table.cell(name, row, "input").split(' ').collect(),
                    expected: table.cell(name, row, "expected").split(' ').collect(),
                })
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// 全部表及其文件名。
    const TABLES: [(&str, &str); 10] = [
        ("property-order.tsv", PROPERTY_ORDER),
        ("variant-order.tsv", VARIANT_ORDER),
        ("variant-compare.tsv", VARIANT_COMPARE),
        ("rule-sort.tsv", RULE_SORT),
        ("natural-compare.tsv", NATURAL_COMPARE),
        ("breakpoint-compare.tsv", BREAKPOINT_COMPARE),
        ("natural-compare-vectors.tsv", NATURAL_COMPARE_VECTORS),
        ("class-order-vectors.tsv", CLASS_ORDER_VECTORS),
        ("theme.tsv", THEME),
        ("preflight.tsv", PREFLIGHT),
    ];

    /// 读表头里某个键的值。
    fn header<'a>(name: &str, source: &'a str, key: &str) -> &'a str {
        source
            .lines()
            .filter_map(|line| line.strip_prefix("# ")?.split_once(": "))
            .find(|(found, _)| *found == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("data/{name} 缺少表头 `{key}`"))
    }

    fn table(name: &str) -> Table {
        let source = TABLES
            .iter()
            .find(|(found, _)| *found == name)
            .map(|(_, source)| *source)
            .unwrap_or_else(|| panic!("未登记的表 {name}"));
        Table::parse(name, source)
    }

    fn is_hex_sha256(value: &str) -> bool {
        value.len() == 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    }

    #[test]
    fn every_table_records_the_pinned_provenance() {
        for (name, source) in TABLES {
            assert_eq!(header(name, source, "commit"), TAILWIND_COMMIT, "{name}");
            assert_eq!(header(name, source, "version"), TAILWIND_VERSION, "{name}");
            assert!(
                header(name, source, "source").starts_with("packages/tailwindcss/"),
                "{name}",
            );
            assert!(is_hex_sha256(header(name, source, "sha256")), "{name}");
            assert!(!table(name).rows().is_empty(), "{name}");
        }
    }

    #[test]
    fn property_order_indices_are_contiguous_unique_and_in_source_order() {
        let name = "property-order.tsv";
        let table = table(name);
        let mut previous_line = 0;
        for (position, row) in table.rows().iter().enumerate() {
            assert_eq!(table.number(name, row, "index") as usize, position);
            let property = table.cell(name, row, "property");
            let letters = property
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
            let standard = letters && !property.starts_with("--");
            let custom = property.starts_with("--tw-");
            assert!(standard || custom, "{property}");
            let line = table.number(name, row, "line");
            assert!(line > previous_line, "{property} 的行号没有递增");
            previous_line = line;
        }
        assert_eq!(property_order::len(), table.rows().len());
        assert_eq!(property_order::properties().len(), property_order::len());
        assert_eq!(property_order::index_of("container-type"), Some(0));
        assert_eq!(
            property_order::index_of("forced-color-adjust"),
            Some((property_order::len() - 1) as u16),
        );
        assert_eq!(property_order::index_of("not-a-property"), None);
        assert_eq!(property_order::source_line(0), Some(2));
    }

    #[test]
    fn variant_registration_orders_follow_the_source_and_group_members_share_one_order() {
        let name = "variant-order.tsv";
        let table = table(name);
        let mut previous_order = 0;
        let mut previous_line = 0;
        for row in table.rows() {
            let order = table.number(name, row, "order");
            let line = table.number(name, row, "line");
            assert!(order >= previous_order, "注册顺序必须不降");
            assert!(line > previous_line, "注册语句必须按源码顺序");
            previous_order = order;
            previous_line = line;
        }
        let variants = variant_order::variants();
        assert_eq!(variants.len(), table.rows().len());
        let mut orders: Vec<u16> = variants.iter().map(|variant| variant.order).collect();
        orders.dedup();
        assert_eq!(
            orders,
            (1..=orders.len() as u16).collect::<Vec<_>>(),
            "注册序号应从 1 起连续",
        );
        for variant in variants {
            assert!(!variant.name.is_empty());
            match (variant.group, variant.theme) {
                (None, None) => {}
                (Some(group), Some(theme)) => {
                    assert!(matches!(group, "max" | "min" | "@max" | "@"), "{group}");
                    assert!(matches!(theme, "--breakpoint" | "--container"), "{theme}");
                    let members = variants
                        .iter()
                        .filter(|other| other.group == Some(group))
                        .count();
                    assert!(members >= 1);
                }
                other => panic!("group 与 theme 必须同时出现或同时缺席：{other:?}"),
            }
        }
        let hover = variant_order::get("hover").expect("hover 已注册");
        let focus = variant_order::get("focus").expect("focus 已注册");
        let dark = variant_order::get("dark").expect("dark 已注册");
        assert!(hover.order < focus.order && focus.order < dark.order);
        assert_eq!(variant_order::get("not-a-variant"), None);
        assert_eq!(
            variant_order::get("@theme(--breakpoint)").map(|variant| variant.theme),
            Some(Some("--breakpoint")),
        );
    }

    #[test]
    fn sort_keys_are_numbered_per_scope_against_known_files() {
        let keys = sort_keys::all();
        assert_eq!(keys.len(), 34);
        let scopes = [
            "compare",
            "variant-rank",
            "variant-mask",
            "rule-sort",
            "property-sort",
            "natural-compare",
            "breakpoint-compare",
        ];
        for scope in scopes {
            let steps: Vec<u16> = sort_keys::scope(scope).map(|key| key.step).collect();
            assert_eq!(
                steps,
                (1..=steps.len() as u16).collect::<Vec<_>>(),
                "{scope} 的 step 必须从 1 起连续",
            );
            assert!(!steps.is_empty(), "{scope}");
        }
        for key in keys {
            assert!(matches!(
                key.file,
                "src/variants.ts"
                    | "src/design-system.ts"
                    | "src/compile.ts"
                    | "src/utils/compare.ts"
                    | "src/utils/compare-breakpoints.ts",
            ));
            assert!(key.line > 0);
            assert!(!key.anchor.is_empty());
        }
        let compare: Vec<&str> = sort_keys::scope("compare").map(|key| key.key).collect();
        assert_eq!(compare.first(), Some(&"identity"));
        assert_eq!(compare.last(), Some(&"functional-value"));
        let rule_sort: Vec<&str> = sort_keys::scope("rule-sort").map(|key| key.key).collect();
        assert_eq!(
            rule_sort,
            [
                "variant-mask-numeric",
                "property-first-difference-asc",
                "declaration-count-desc",
                "candidate-natural-compare",
            ],
        );
    }

    #[test]
    fn theme_variables_are_unique_and_grouped_by_block() {
        let name = "theme.tsv";
        let table = table(name);
        let variables = theme::variables();
        assert_eq!(variables.len(), table.rows().len());
        let mut seen = HashMap::new();
        let mut previous: Option<(&str, u32)> = None;
        for variable in variables {
            assert!(variable.name.starts_with("--"), "{}", variable.name);
            assert!(!variable.value.is_empty(), "{}", variable.name);
            assert!(
                matches!(variable.block, "default" | "default inline reference"),
                "{}",
                variable.block,
            );
            assert!(
                seen.insert(variable.name, variable.line).is_none(),
                "{}",
                variable.name
            );
            if let Some((block, line)) = previous
                && block == variable.block
            {
                assert!(variable.line > line, "{} 的行号没有递增", variable.name);
            }
            previous = Some((variable.block, variable.line));
        }
        assert_eq!(
            theme::get("--spacing").map(|variable| variable.value),
            Some("0.25rem")
        );
        assert_eq!(
            theme::get("--breakpoint-md").map(|variable| variable.value),
            Some("48rem")
        );
        assert_eq!(theme::get("--nope"), None);
        let colors: Vec<&str> = theme::namespace("--color")
            .map(|variable| variable.name)
            .collect();
        assert!(colors.contains(&"--color-red-500"));
        assert!(colors.iter().all(|name| name.starts_with("--color-")));
        let breakpoints: Vec<&str> = theme::namespace("--breakpoint")
            .map(|variable| variable.name)
            .collect();
        assert_eq!(
            breakpoints,
            [
                "--breakpoint-sm",
                "--breakpoint-md",
                "--breakpoint-lg",
                "--breakpoint-xl",
                "--breakpoint-2xl",
            ],
        );
    }

    #[test]
    fn preflight_subset_is_the_adopted_declarations_of_adr_0075() {
        let name = "preflight.tsv";
        let table = table(name);
        let declarations = preflight::all();
        assert_eq!(declarations.len(), table.rows().len());
        let mut previous_line = 0;
        for declaration in declarations {
            assert!(!declaration.selector.is_empty());
            assert!(!declaration.value.is_empty());
            assert!(declaration.line > previous_line);
            previous_line = declaration.line;
        }
        let adopted: Vec<(&str, &str)> = preflight::adopted()
            .map(|declaration| (declaration.selector, declaration.property))
            .collect();
        assert_eq!(
            adopted,
            [
                (
                    "*, ::after, ::before, ::backdrop, ::file-selector-button",
                    "box-sizing"
                ),
                (
                    "*, ::after, ::before, ::backdrop, ::file-selector-button",
                    "margin"
                ),
                (
                    "*, ::after, ::before, ::backdrop, ::file-selector-button",
                    "padding"
                ),
                (
                    "*, ::after, ::before, ::backdrop, ::file-selector-button",
                    "border"
                ),
                ("html, :host", "line-height"),
                ("html, :host", "tab-size"),
                ("a", "color"),
                ("a", "text-decoration"),
                ("table", "border-collapse"),
                ("ol, ul, menu", "list-style"),
                (
                    "img, svg, video, canvas, audio, iframe, embed, object",
                    "display"
                ),
                ("img, video", "max-width"),
                (
                    "button, input, select, optgroup, textarea, ::file-selector-button",
                    "font"
                ),
                (
                    "button, input, select, optgroup, textarea, ::file-selector-button",
                    "color"
                ),
                (
                    "button, input, select, optgroup, textarea, ::file-selector-button",
                    "border-radius"
                ),
                (
                    "button, input, select, optgroup, textarea, ::file-selector-button",
                    "background-color"
                ),
            ],
        );
    }

    fn is_permutation(left: &[&str], right: &[&str]) -> bool {
        let mut left = left.to_vec();
        let mut right = right.to_vec();
        left.sort_unstable();
        right.sort_unstable();
        left == right
    }

    #[test]
    fn reference_vectors_are_well_formed() {
        let natural = vectors::natural_compare();
        assert_eq!(natural.len(), 16);
        for vector in natural {
            match vector {
                vectors::NaturalCompare::Pair { a, b, expected } => {
                    assert!(matches!(expected, -1..=1));
                    if a == b {
                        assert_eq!(*expected, 0);
                    } else {
                        assert_ne!(*expected, 0);
                    }
                }
                vectors::NaturalCompare::Sort { input, sorted } => {
                    assert!(!input.is_empty());
                    assert!(is_permutation(input, sorted), "{input:?} → {sorted:?}");
                }
            }
        }
        let class_order = vectors::class_order();
        assert_eq!(class_order.len(), 6);
        for vector in class_order {
            assert!(is_permutation(&vector.input, &vector.expected));
        }
        assert_eq!(
            class_order[0].expected,
            ["p-1", "px-3", "py-3"],
            "padding → padding-inline → padding-block",
        );
    }
}

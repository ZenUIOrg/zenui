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
#[cfg(test)]
const VARIANT_COMPARE: &str = include_str!("../data/variant-compare.tsv");
#[cfg(test)]
const RULE_SORT: &str = include_str!("../data/rule-sort.tsv");
#[cfg(test)]
const NATURAL_COMPARE: &str = include_str!("../data/natural-compare.tsv");
#[cfg(test)]
const BREAKPOINT_COMPARE: &str = include_str!("../data/breakpoint-compare.tsv");
#[cfg(test)]
const VARIANT_RANK: &str = include_str!("../data/variant-rank.tsv");
#[cfg(test)]
const REFERENCE_VECTORS: &str = include_str!("../data/reference-vectors.tsv");
#[cfg(test)]
const NATURAL_COMPARE_VECTORS: &str = include_str!("../data/natural-compare-vectors.tsv");
#[cfg(test)]
const CLASS_ORDER_VECTORS: &str = include_str!("../data/class-order-vectors.tsv");
const THEME: &str = include_str!("../data/theme.tsv");
#[cfg(test)]
const PREFLIGHT: &str = include_str!("../data/preflight.tsv");
const STATIC_UTILITIES: &str = include_str!("../data/static-utilities.tsv");
#[cfg(test)]
const UTILITY_PARITY_VECTORS: &str = include_str!("../data/utility-parity-vectors.tsv");
#[cfg(test)]
const VARIANT_PARITY_VECTORS: &str = include_str!("../data/variant-parity-vectors.tsv");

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

fn unescape_cell(value: &str) -> String {
    if !value.contains('\\') {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('s') => out.push(' '),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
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

/// 判定表：`Variants.compare`、`compareBreakpointVariants`、`compareBreakpoints`、
/// 自然比较、规则排序、属性排序键、变体名次与变体位掩码。
///
/// 每个 scope 是一个完整的判定过程：行按 `(step, arm)` 升序求值，从第一行开始。
/// 行的 `guard` 成立即命中（`-` 恒成立，`else` 表示同一步里前面的行都没有命中）；
/// 命中后按 `kind` 处理；没有命中任何行时接着看同一步的下一行，行用完时继续到
/// 最后一行记的 `exit`。字段含义与求值规则见 `data/README.md`。
#[cfg(test)]
pub mod decisions {
    use super::{
        BREAKPOINT_COMPARE, NATURAL_COMPARE, RULE_SORT, Table, VARIANT_COMPARE, VARIANT_RANK,
    };
    use std::sync::OnceLock;

    /// 一行命中后的动作。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        /// 函数返回 `result`。
        Return,
        /// 不改状态，继续到 `exit`。
        Next,
        /// 执行 `result`，继续到 `exit`。
        Set,
        /// 执行 `result`，回到最近的前面 `Loop` 行。
        Continue,
        /// 循环头：`guard` 成立就进入下一步（循环体），循环体结束后回到本行；
        /// 不成立就继续到 `exit`。
        Loop,
        /// `||` 链的一个操作数，链值被赋值：`result` 为真时链结束并继续到 `exit`，
        /// 为假时继续到下一步。
        Value,
        /// `||` 链的一个操作数，链值是函数的返回值。
        Yield,
    }

    /// 一行不返回时继续的位置。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Exit {
        /// 函数到此结束。
        End,
        /// 回到最近的前面 `Loop` 行。
        Back,
        /// 继续到本 scope 的第 n 步。
        Step(u16),
    }

    /// 判定表的一行。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Decision {
        /// 在所属 scope 内的步，从 1 开始，按源码顺序编号。
        pub step: u16,
        /// 步内的行：0 表示没有 `guard` 的无条件行，其余从 1 起依次尝试。
        pub arm: u16,
        /// 所属的判定过程。
        pub scope: &'static str,
        /// 行的名字，在 scope 内唯一。
        pub key: &'static str,
        /// 命中后的动作。
        pub kind: Kind,
        /// 源码里的条件原文；`-` 恒成立，`else` 表示同一步里前面的行都没有命中。
        pub guard: &'static str,
        /// 源码里的表达式原文，多条语句用 `\n` 分隔；`-` 表示没有。
        pub result: &'static str,
        /// 这一行不返回时继续的位置。
        pub exit: Exit,
        /// 这一行对应的源码片段，换行写成 `\n`。
        pub source: &'static str,
        /// 钉住源码里的文件。
        pub file: &'static str,
        /// `source` 在钉住源码里的起始行号。
        pub line: u32,
    }

    fn rows() -> &'static [Decision] {
        static ROWS: OnceLock<Vec<Decision>> = OnceLock::new();
        ROWS.get_or_init(|| {
            let mut rows = Vec::new();
            for (name, source) in [
                ("variant-compare.tsv", VARIANT_COMPARE),
                ("rule-sort.tsv", RULE_SORT),
                ("natural-compare.tsv", NATURAL_COMPARE),
                ("breakpoint-compare.tsv", BREAKPOINT_COMPARE),
                ("variant-rank.tsv", VARIANT_RANK),
            ] {
                let table = Table::parse(name, source);
                for row in table.rows() {
                    let kind = match table.cell(name, row, "kind") {
                        "return" => Kind::Return,
                        "next" => Kind::Next,
                        "set" => Kind::Set,
                        "continue" => Kind::Continue,
                        "loop" => Kind::Loop,
                        "value" => Kind::Value,
                        "yield" => Kind::Yield,
                        other => panic!("data/{name} 的 kind 列出现未知值 `{other}`"),
                    };
                    let exit = match table.cell(name, row, "exit") {
                        "-" => Exit::End,
                        "back" => Exit::Back,
                        step => Exit::Step(
                            step.parse()
                                .unwrap_or_else(|_| panic!("data/{name} 的 exit 列不是 step")),
                        ),
                    };
                    rows.push(Decision {
                        step: table.number(name, row, "step") as u16,
                        arm: table.number(name, row, "arm") as u16,
                        scope: table.cell(name, row, "scope"),
                        key: table.cell(name, row, "key"),
                        kind,
                        guard: table.cell(name, row, "guard"),
                        result: table.cell(name, row, "result"),
                        exit,
                        source: table.cell(name, row, "source"),
                        file: table.cell(name, row, "file"),
                        line: table.number(name, row, "line"),
                    });
                }
            }
            rows
        })
    }

    /// 全部判定行，按表与 `(step, arm)` 排列。
    pub fn all() -> &'static [Decision] {
        rows()
    }

    /// 某个 scope 的判定行，按求值顺序。
    pub fn scope(scope: &str) -> impl Iterator<Item = &'static Decision> {
        rows().iter().filter(move |row| row.scope == scope)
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
#[cfg(test)]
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
#[cfg(test)]
pub mod vectors {
    use super::{CLASS_ORDER_VECTORS, NATURAL_COMPARE_VECTORS, REFERENCE_VECTORS, Table};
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

    /// 判定表的一行参考向量：安装的 Tailwind 运行时对一对输入的求值结果。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Reference {
        /// 判定表的 scope。
        pub scope: &'static str,
        /// 判定行的 key。
        pub key: &'static str,
        /// 判定行的 arm。
        pub arm: u16,
        /// 左侧输入；编码见 `data/README.md`。
        pub a: &'static str,
        /// 右侧输入；`-` 表示没有。
        pub z: &'static str,
        /// 运行时给出的结果；编码见 `data/README.md`。
        pub expected: &'static str,
    }

    /// `reference-vectors.tsv` 的全部向量。
    pub fn reference() -> &'static [Reference] {
        static VECTORS: OnceLock<Vec<Reference>> = OnceLock::new();
        VECTORS.get_or_init(|| {
            let name = "reference-vectors.tsv";
            let table = Table::parse(name, REFERENCE_VECTORS);
            table
                .rows()
                .iter()
                .map(|row| Reference {
                    scope: table.cell(name, row, "scope"),
                    key: table.cell(name, row, "key"),
                    arm: table.number(name, row, "arm") as u16,
                    a: table.cell(name, row, "a"),
                    z: table.cell(name, row, "z"),
                    expected: table.cell(name, row, "expected"),
                })
                .collect()
        })
    }
}

/// `static-utilities.tsv`：Tailwind CSS 4.3.5 全部 889 个主题无关纯静态工具表。
pub mod static_utilities {
    use super::{STATIC_UTILITIES, Table, unescape_cell};
    use crate::order::AstNode;
    use crate::properties::at_root_properties;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    struct StaticTable {
        names: Vec<&'static str>,
        entries: HashMap<&'static str, Vec<AstNode>>,
    }

    enum PendingGroup {
        AtRoot(Vec<&'static str>),
        Rule {
            selector: &'static str,
            nodes: Vec<AstNode>,
        },
        AtRule {
            name: &'static str,
            params: &'static str,
            nodes: Vec<AstNode>,
        },
    }

    fn flush_group(pending: &mut Option<PendingGroup>, out: &mut Vec<AstNode>) {
        let Some(group) = pending.take() else {
            return;
        };
        match group {
            PendingGroup::AtRoot(props) => out.push(at_root_properties(&props)),
            PendingGroup::Rule { selector, nodes } => out.push(AstNode::Rule {
                selector: selector.to_owned(),
                nodes,
            }),
            PendingGroup::AtRule {
                name,
                params,
                nodes,
            } => out.push(AstNode::AtRule {
                name: name.to_owned(),
                params: params.to_owned(),
                nodes,
            }),
        }
    }

    fn load() -> &'static StaticTable {
        static TABLE: OnceLock<StaticTable> = OnceLock::new();
        TABLE.get_or_init(|| {
            let file = "static-utilities.tsv";
            let table = Table::parse(file, STATIC_UTILITIES);
            let mut names = Vec::new();
            let mut entries: HashMap<&'static str, Vec<AstNode>> = HashMap::new();
            let mut current_name: Option<&'static str> = None;
            let mut current_nodes: Vec<AstNode> = Vec::new();
            let mut pending: Option<PendingGroup> = None;

            for row in table.rows() {
                let util_name = table.cell(file, row, "name");
                let scope = table.cell(file, row, "scope");
                let property = table.cell(file, row, "property");
                let value = table.cell(file, row, "value");

                if current_name != Some(util_name) {
                    if let Some(prev) = current_name.take() {
                        flush_group(&mut pending, &mut current_nodes);
                        names.push(prev);
                        entries.insert(prev, std::mem::take(&mut current_nodes));
                    }
                    current_name = Some(util_name);
                }

                if scope == "-" {
                    flush_group(&mut pending, &mut current_nodes);
                    current_nodes.push(AstNode::decl(property, unescape_cell(value)));
                } else if scope == "at-root" {
                    if let Some(PendingGroup::AtRoot(ref mut props)) = pending {
                        props.push(property);
                    } else {
                        flush_group(&mut pending, &mut current_nodes);
                        pending = Some(PendingGroup::AtRoot(vec![property]));
                    }
                } else if let Some(selector) = scope.strip_prefix("rule:") {
                    let decl = AstNode::decl(property, unescape_cell(value));
                    if let Some(PendingGroup::Rule {
                        selector: prev,
                        ref mut nodes,
                    }) = pending
                        && prev == selector
                    {
                        nodes.push(decl);
                    } else {
                        flush_group(&mut pending, &mut current_nodes);
                        pending = Some(PendingGroup::Rule {
                            selector,
                            nodes: vec![decl],
                        });
                    }
                } else if let Some(at_head) = scope.strip_prefix("at:") {
                    let (at_name, at_params) = at_head.split_once(' ').unwrap_or((at_head, ""));
                    let decl = AstNode::decl(property, unescape_cell(value));
                    if let Some(PendingGroup::AtRule {
                        name: prev_name,
                        params: prev_params,
                        ref mut nodes,
                    }) = pending
                        && prev_name == at_name
                        && prev_params == at_params
                    {
                        nodes.push(decl);
                    } else {
                        flush_group(&mut pending, &mut current_nodes);
                        pending = Some(PendingGroup::AtRule {
                            name: at_name,
                            params: at_params,
                            nodes: vec![decl],
                        });
                    }
                } else {
                    panic!("data/{file} 含未知 scope `{scope}`");
                }
            }

            if let Some(last) = current_name {
                flush_group(&mut pending, &mut current_nodes);
                names.push(last);
                entries.insert(last, current_nodes);
            }

            StaticTable { names, entries }
        })
    }

    /// 按工具名查找纯静态工具的预解析 CSS AST 节点。
    pub fn get(name: &str) -> Option<&'static [AstNode]> {
        load().entries.get(name).map(Vec::as_slice)
    }

    /// 检查给定类名是否在纯静态工具表中。
    pub fn has(name: &str) -> bool {
        load().entries.contains_key(name)
    }

    /// 纯静态工具表中的工具数量（889）。
    pub fn len() -> usize {
        load().names.len()
    }

    /// 纯静态工具表是否为空。
    pub fn is_empty() -> bool {
        load().names.is_empty()
    }

    /// 全部纯静态工具名（按字典序）。
    pub fn names() -> impl Iterator<Item = &'static str> {
        load().names.iter().copied()
    }
}

/// `utility-parity-vectors.tsv`：全注册表离线差分参考向量（仅测试加载）。
#[cfg(test)]
pub(crate) mod utility_parity_vectors {
    use super::{Table, UTILITY_PARITY_VECTORS, unescape_cell};
    use std::sync::OnceLock;

    /// 单条离线差分测试向量。
    pub(crate) struct UtilityParityVector {
        pub scope: &'static str,
        pub theme: &'static str,
        pub input: &'static str,
        pub expected: String,
    }

    pub(crate) fn all() -> &'static [UtilityParityVector] {
        static VECTORS: OnceLock<Vec<UtilityParityVector>> = OnceLock::new();
        VECTORS.get_or_init(|| {
            let file = "utility-parity-vectors.tsv";
            let table = Table::parse(file, UTILITY_PARITY_VECTORS);
            table
                .rows()
                .iter()
                .map(|row| UtilityParityVector {
                    scope: table.cell(file, row, "scope"),
                    theme: table.cell(file, row, "theme"),
                    input: table.cell(file, row, "input"),
                    expected: unescape_cell(table.cell(file, row, "expected")),
                })
                .collect()
        })
    }
}

/// `variant-parity-vectors.tsv`：全量 88 注册变体 + 复合/任意变体下沉离线差分向量（仅测试加载）。
#[cfg(test)]
pub(crate) mod variant_parity_vectors {
    use super::{Table, VARIANT_PARITY_VECTORS, unescape_cell};
    use std::sync::OnceLock;

    /// 单条变体下沉离线差分测试向量。
    pub(crate) struct VariantParityVector {
        pub category: &'static str,
        pub registered: &'static str,
        pub candidate: &'static str,
        pub emitted: bool,
        pub css: String,
    }

    pub(crate) fn all() -> &'static [VariantParityVector] {
        static VECTORS: OnceLock<Vec<VariantParityVector>> = OnceLock::new();
        VECTORS.get_or_init(|| {
            let file = "variant-parity-vectors.tsv";
            let table = Table::parse(file, VARIANT_PARITY_VECTORS);
            table
                .rows()
                .iter()
                .map(|row| VariantParityVector {
                    category: table.cell(file, row, "category"),
                    registered: table.cell(file, row, "registered"),
                    candidate: table.cell(file, row, "candidate"),
                    emitted: table.cell(file, row, "emitted") == "1",
                    css: unescape_cell(table.cell(file, row, "css")),
                })
                .collect()
        })
    }
}

#[cfg(test)]
#[path = "tables_tests.rs"]
mod tests;

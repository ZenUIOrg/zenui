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
const VARIANT_RANK: &str = include_str!("../data/variant-rank.tsv");
const REFERENCE_VECTORS: &str = include_str!("../data/reference-vectors.tsv");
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

/// 判定表：`Variants.compare`、`compareBreakpointVariants`、`compareBreakpoints`、
/// 自然比较、规则排序、属性排序键、变体名次与变体位掩码。
///
/// 每个 scope 是一个完整的判定过程：行按 `(step, arm)` 升序求值，从第一行开始。
/// 行的 `guard` 成立即命中（`-` 恒成立，`else` 表示同一步里前面的行都没有命中）；
/// 命中后按 `kind` 处理；没有命中任何行时接着看同一步的下一行，行用完时继续到
/// 最后一行记的 `exit`。字段含义与求值规则见 `data/README.md`。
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

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::decisions::{Decision, Exit, Kind};
    use super::variant_order::VariantKind;
    use super::*;
    use crate::digest::sha256_hex;

    /// 全部表：文件名、入库内容、来源文件、来源文件的 sha256、入库内容的 sha256。
    ///
    /// 来源是 `packages/tailwindcss/…` 时指钉住 commit 里的 git blob；
    /// `reference-vectors.tsv` 的来源是 npm 包的构建产物，它的摘要是产物文件的摘要。
    const TABLES: [(&str, &str, &str, &str, &str); 12] = [
        (
            "property-order.tsv",
            PROPERTY_ORDER,
            "packages/tailwindcss/src/property-order.ts",
            "66e54b15f820e1c125f4c612709461e116542098eba01e91fbea244054d3cfa3",
            "522827b107900695fcf8dd13c486e1a8d22801bfaae43f87dbe068f244272e47",
        ),
        (
            "variant-order.tsv",
            VARIANT_ORDER,
            "packages/tailwindcss/src/variants.ts",
            "a4a3ff66b58fc0fd19b1b350a6de05afb498d81286d7c76e2a818b6bc52778d5",
            "2f9a873d30f048d887693f9d6f8aa70e7e6ebea3f3da63f8605d9978af733642",
        ),
        (
            "variant-compare.tsv",
            VARIANT_COMPARE,
            "packages/tailwindcss/src/variants.ts",
            "a4a3ff66b58fc0fd19b1b350a6de05afb498d81286d7c76e2a818b6bc52778d5",
            "d999bb21c289d1a36bdecd16162613b9c15667abcf2e25b7bdf28cd69d1037d8",
        ),
        (
            "variant-rank.tsv",
            VARIANT_RANK,
            "packages/tailwindcss/src/design-system.ts",
            "6249a01353c7762b8e02f6f55c549dea540b4fced70bf2b765a081cdcc404af9",
            "7bb9b64b62c873d19ae74927e093ddc4727a142c5768541b76a7460fa5218f2d",
        ),
        (
            "rule-sort.tsv",
            RULE_SORT,
            "packages/tailwindcss/src/compile.ts",
            "4c9ec493238c2d521765b17d6abaa6062db9385c8609fc2ab1d5a5600e6a17bd",
            "459de9e34198515f149b97fceef9a96307100f6373d00cacd01595dd3b4d106b",
        ),
        (
            "natural-compare.tsv",
            NATURAL_COMPARE,
            "packages/tailwindcss/src/utils/compare.ts",
            "c25ec26694d1cd793fad466aaaf515aab682c61b5ec47aa76bbeb415ae7a6c52",
            "b5dcf295950e412b108e4b745f54250ce5daaf25d14110aa5bdd83fe5ea65485",
        ),
        (
            "breakpoint-compare.tsv",
            BREAKPOINT_COMPARE,
            "packages/tailwindcss/src/utils/compare-breakpoints.ts",
            "4419e9084f2338202238bc6ac1adb75754c3c160c4b57c9f58907ba5bbfd5ad6",
            "21da977a68e981a78db7f767e9b8dbf8a4392a581c3aa29e5a6f31225a6e0ff9",
        ),
        (
            "natural-compare-vectors.tsv",
            NATURAL_COMPARE_VECTORS,
            "packages/tailwindcss/src/utils/compare.test.ts",
            "9e871715545809993d86efdb4870e0102db51738937850dfefd2e28212fba380",
            "43fd622968d1d73d85666db880a05331579c7733f3f5c02f80f5d3476ed5fb5d",
        ),
        (
            "class-order-vectors.tsv",
            CLASS_ORDER_VECTORS,
            "packages/tailwindcss/src/sort.test.ts",
            "bb6e83d7d1646f83d67a2e0bc8c69557105b887f39c2ae77fb6db8e767239eb0",
            "5513759b1a2cbd392582e447f67e990447c0b7500b2c89f672fbe6d66839590f",
        ),
        (
            "reference-vectors.tsv",
            REFERENCE_VECTORS,
            "npm:tailwindcss@4.3.5/dist/lib.mjs",
            "9a0dc742f5553543b0af49e300f789334822f94c80ddd314d5e691f601969be9",
            "3dda02eb4e9835922110d029bd8f33c5ea51744808b731e29f5e00b8c2bbdf4f",
        ),
        (
            "theme.tsv",
            THEME,
            "packages/tailwindcss/theme.css",
            "443d7af364200f8ec8352dc78e39485a118a1840d498c97967bf0ae402b39167",
            "775b6ba1ef9392606fa3e4ac64653b37f04fe7251fa43d91d32da658d0aadb61",
        ),
        (
            "preflight.tsv",
            PREFLIGHT,
            "packages/tailwindcss/preflight.css",
            "ace8310eed6dc5568a56fc16e1d695cf58da7528d81d66d81649e93cce644df6",
            "1a6ebbb0e8942fcc07356088b3d630a92c9e34e18525eb6dfc2f12f859c03d84",
        ),
    ];

    /// 判定表的全部 scope。
    const SCOPES: [&str; 8] = [
        "compare",
        "breakpoint-variants",
        "breakpoint-compare",
        "natural-compare",
        "rule-sort",
        "property-sort",
        "variant-rank",
        "variant-mask",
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
            .find(|(found, ..)| *found == name)
            .map(|(_, source, ..)| *source)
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
    fn tables_are_pinned_to_their_sources_and_content_digests() {
        for (name, source, file, source_digest, digest) in TABLES {
            assert_eq!(header(name, source, "commit"), TAILWIND_COMMIT, "{name}");
            assert_eq!(header(name, source, "version"), TAILWIND_VERSION, "{name}");
            assert_eq!(header(name, source, "source"), file, "{name}");
            assert_eq!(header(name, source, "sha256"), source_digest, "{name}");
            assert!(is_hex_sha256(source_digest), "{name}");
            assert!(
                file.starts_with("packages/tailwindcss/") || file.starts_with("npm:tailwindcss@"),
                "{name}: 来源既不是钉住 commit 的文件，也不是 npm 包的构建产物",
            );
            assert_eq!(sha256_hex(source.as_bytes()), digest, "{name} 的内容变了");
            assert!(!table(name).rows().is_empty(), "{name}");
        }
    }

    #[test]
    fn property_order_indices_are_contiguous_unique_and_in_source_order() {
        let name = "property-order.tsv";
        let table = table(name);
        let mut names = HashSet::new();
        let mut previous_line = 0;
        for (position, row) in table.rows().iter().enumerate() {
            assert_eq!(table.number(name, row, "index") as usize, position);
            let property = table.cell(name, row, "property");
            assert!(names.insert(property), "属性名重复：{property}");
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
            assert!(line >= previous_line, "注册语句必须按源码顺序");
            previous_order = order;
            previous_line = line;
        }
        let variants = variant_order::variants();
        assert_eq!(variants.len(), 88);
        assert_eq!(variants.len(), table.rows().len());
        let mut names = HashSet::new();
        for variant in variants {
            assert!(names.insert(variant.name), "变体名重复：{}", variant.name);
        }
        let mut orders: Vec<u16> = variants.iter().map(|variant| variant.order).collect();
        orders.dedup();
        assert_eq!(
            orders,
            (1..=orders.len() as u16).collect::<Vec<_>>(),
            "注册序号应从 1 起连续",
        );
        // 同一条注册语句展开的主题键共享 order、group 与 theme。
        for pair in variants.windows(2) {
            if pair[0].line == pair[1].line {
                assert_eq!(pair[0].order, pair[1].order);
                assert_eq!(pair[0].group, pair[1].group);
                assert_eq!(pair[0].theme, pair[1].theme);
            }
        }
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
        // 默认主题的断点变体与 min 同组，名字来自 theme.css 的 --breakpoint-*。
        for breakpoint in ["sm", "md", "lg", "xl", "2xl"] {
            let variant = variant_order::get(breakpoint).unwrap_or_else(|| panic!("{breakpoint}"));
            assert_eq!(variant.order, variant_order::get("min").expect("min").order);
            assert_eq!(variant.kind, VariantKind::Static);
            assert_eq!(variant.group, Some("min"));
            assert_eq!(variant.theme, Some("--breakpoint"));
        }
    }

    fn assert_decision_scope(scope: &str, rows: &[&Decision]) {
        assert!(!rows.is_empty(), "{scope}");
        let mut steps: Vec<u16> = rows.iter().map(|row| row.step).collect();
        steps.dedup();
        assert_eq!(
            steps,
            (1..=steps.len() as u16).collect::<Vec<_>>(),
            "{scope} 的 step 必须从 1 起连续",
        );
        for pair in rows.windows(2) {
            assert!(
                (pair[0].step, pair[0].arm) < (pair[1].step, pair[1].arm),
                "{scope} 的行必须按 (step, arm) 升序",
            );
        }
        for step in &steps {
            let arms: Vec<&Decision> = rows
                .iter()
                .copied()
                .filter(|row| row.step == *step)
                .collect();
            if arms.len() == 1 && arms[0].arm == 0 {
                assert_eq!(arms[0].guard, "-", "{scope} 第 {step} 步");
                continue;
            }
            let numbers: Vec<u16> = arms.iter().map(|row| row.arm).collect();
            assert_eq!(
                numbers,
                (1..=arms.len() as u16).collect::<Vec<_>>(),
                "{scope} 第 {step} 步的 arm 必须从 1 起连续",
            );
            if arms.len() > 1 {
                assert_eq!(arms[arms.len() - 1].guard, "else", "{scope} 第 {step} 步");
            }
            for row in &arms[..arms.len() - 1] {
                assert!(
                    !matches!(row.guard, "-" | "else"),
                    "{scope}.{}：只有最后一行可以是 else 或无条件",
                    row.key,
                );
            }
        }
        let mut keys = HashSet::new();
        let mut seen_loop = false;
        for row in rows {
            assert!(keys.insert(row.key), "{scope}.{} 重复", row.key);
            assert!(
                matches!(
                    row.file,
                    "src/variants.ts"
                        | "src/design-system.ts"
                        | "src/compile.ts"
                        | "src/utils/compare.ts"
                        | "src/utils/compare-breakpoints.ts",
                ),
                "{scope}.{}",
                row.key,
            );
            assert!(
                row.line > 0 && !row.source.is_empty(),
                "{scope}.{}",
                row.key
            );
            if row.arm != 0 {
                assert!(!row.guard.is_empty(), "{scope}.{}", row.key);
            }
            if !matches!(row.kind, Kind::Next | Kind::Loop | Kind::Continue) {
                assert!(
                    !row.result.is_empty() && row.result != "-",
                    "{scope}.{} 需要 result",
                    row.key,
                );
            }
            match row.exit {
                Exit::End => assert!(
                    matches!(row.kind, Kind::Return | Kind::Yield),
                    "{scope}.{}：只有 return / yield 行可以结束函数",
                    row.key,
                ),
                Exit::Back => assert!(seen_loop, "{scope}.{}：back 之前没有 loop 行", row.key),
                Exit::Step(target) => {
                    assert!(
                        (1..=steps.len() as u16).contains(&target),
                        "{scope}.{}",
                        row.key
                    )
                }
            }
            if row.kind == Kind::Loop {
                seen_loop = true;
            }
        }
    }

    #[test]
    fn decision_tables_cover_every_branch_with_exact_conditions() {
        let all = decisions::all();
        assert_eq!(all.len(), 120);
        let mut total = 0;
        for scope in SCOPES {
            let rows: Vec<&Decision> = decisions::scope(scope).collect();
            assert_decision_scope(scope, &rows);
            total += rows.len();
        }
        assert_eq!(total, all.len(), "判定行只属于已登记的 scope");
        let compare: Vec<&str> = decisions::scope("compare").map(|row| row.key).collect();
        assert_eq!(compare.first(), Some(&"identity"));
        assert_eq!(compare.last(), Some(&"value-greater"));
        for key in [
            "z-null",
            "z-arbitrary",
            "z-arbitrary-value",
            "a-modifier",
            "z-modifier",
            "no-modifier",
        ] {
            assert!(compare.contains(&key), "compare 缺少 {key}");
        }
        let natural: Vec<&str> = decisions::scope("natural-compare")
            .map(|row| row.key)
            .collect();
        assert!(natural.contains(&"equal-number-greater"));
        let breakpoint: Vec<&str> = decisions::scope("breakpoint-compare")
            .map(|row| row.key)
            .collect();
        for key in [
            "a-bucket-unit",
            "a-bucket-function",
            "z-bucket-unit",
            "z-bucket-function",
        ] {
            assert!(breakpoint.contains(&key), "breakpoint-compare 缺少 {key}");
        }
        let property: Vec<&str> = decisions::scope("property-sort")
            .map(|row| row.key)
            .collect();
        for key in [
            "seen-tw-sort",
            "tw-sort-valid",
            "tw-sort-invalid",
            "nested-nodes",
        ] {
            assert!(property.contains(&key), "property-sort 缺少 {key}");
        }
        let rule_sort: Vec<&str> = decisions::scope("rule-sort").map(|row| row.key).collect();
        assert_eq!(
            rule_sort,
            [
                "sorting-entries",
                "variant-mask-differs",
                "offset-init",
                "offset-loop",
                "property-difference",
                "declaration-count",
                "candidate-compare",
            ],
        );
    }

    #[test]
    fn every_decision_row_has_a_runtime_reference_vector() {
        let vectors = vectors::reference();
        assert_eq!(vectors.len(), 135);
        let mut covered: HashSet<(&str, &str, u16)> = HashSet::new();
        let mut seen: HashSet<(&str, &str, u16, &str, &str)> = HashSet::new();
        for vector in vectors {
            let row = decisions::scope(vector.scope)
                .find(|row| row.key == vector.key)
                .unwrap_or_else(|| panic!("向量指向不存在的行 {}.{}", vector.scope, vector.key));
            assert_eq!(row.arm, vector.arm, "{}.{}", vector.scope, vector.key);
            assert!(!vector.a.is_empty(), "{}.{}", vector.scope, vector.key);
            assert!(
                seen.insert((vector.scope, vector.key, vector.arm, vector.a, vector.z)),
                "{}.{} 的向量重复",
                vector.scope,
                vector.key,
            );
            covered.insert((vector.scope, vector.key, vector.arm));
            let sign = matches!(vector.expected, "-1" | "0" | "1");
            match vector.scope {
                "compare"
                | "breakpoint-variants"
                | "breakpoint-compare"
                | "natural-compare"
                | "rule-sort" => {
                    assert!(sign, "{}.{}: {}", vector.scope, vector.key, vector.expected);
                    assert_ne!(vector.z, "-", "{}.{}", vector.scope, vector.key);
                }
                "variant-mask" => {
                    if vector.z == "-" {
                        assert!(
                            vector.expected == "null" || vector.expected.parse::<u64>().is_ok(),
                            "variant-mask.{}: {}",
                            vector.key,
                            vector.expected,
                        );
                    } else {
                        assert!(sign, "variant-mask.{}: {}", vector.key, vector.expected);
                    }
                }
                "property-sort" => {
                    assert_eq!(vector.z, "-", "property-sort.{}", vector.key);
                    let (order, count) = vector
                        .expected
                        .split_once(';')
                        .and_then(|(order, count)| {
                            Some((order.strip_prefix("order=")?, count.strip_prefix("count=")?))
                        })
                        .unwrap_or_else(|| {
                            panic!("property-sort.{}: {}", vector.key, vector.expected)
                        });
                    let indices: Vec<u64> = order
                        .split(',')
                        .filter(|part| !part.is_empty())
                        .map(|part| part.parse().expect("属性序号"))
                        .collect();
                    assert!(
                        indices.windows(2).all(|pair| pair[0] < pair[1]),
                        "property-sort.{}: {}",
                        vector.key,
                        vector.expected,
                    );
                    assert!(count.parse::<u64>().is_ok(), "property-sort.{}", vector.key);
                }
                "variant-rank" => {
                    if vector.z == "@again" {
                        assert_eq!(vector.expected, "same", "variant-rank.{}", vector.key);
                    } else {
                        assert_eq!(vector.z, "-", "variant-rank.{}", vector.key);
                        let ranks: Vec<&str> = vector.expected.split(',').collect();
                        assert_eq!(
                            ranks.len(),
                            vector.a.split(',').count(),
                            "variant-rank.{}",
                            vector.key
                        );
                        for rank in ranks {
                            assert!(
                                rank == "-" || rank.parse::<u64>().is_ok(),
                                "variant-rank.{}: {}",
                                vector.key,
                                vector.expected,
                            );
                        }
                    }
                }
                other => panic!("向量指向未登记的 scope {other}"),
            }
        }
        for row in decisions::all() {
            assert!(
                covered.contains(&(row.scope, row.key, row.arm)),
                "{}.{} 没有参考向量",
                row.scope,
                row.key,
            );
        }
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
                variable.name,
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
    fn upstream_reference_vectors_are_well_formed() {
        let natural = vectors::natural_compare();
        assert_eq!(natural.len(), 16);
        let mut pairs: HashMap<(&str, &str), i8> = HashMap::new();
        for vector in natural {
            match vector {
                vectors::NaturalCompare::Pair { a, b, expected } => {
                    assert!(matches!(expected, -1..=1));
                    assert_eq!(*expected == 0, a == b, "{a} / {b}");
                    assert!(pairs.insert((a, b), *expected).is_none(), "{a} / {b} 重复");
                }
                vectors::NaturalCompare::Sort { input, sorted } => {
                    assert!(!input.is_empty());
                    assert!(is_permutation(input, sorted), "{input:?} → {sorted:?}");
                }
            }
        }
        // 成对向量成对出现且符号相反。
        for ((a, b), expected) in &pairs {
            if a != b {
                assert_eq!(pairs.get(&(b, a)), Some(&-*expected), "{a} / {b}");
            }
        }
        let class_order = vectors::class_order();
        assert_eq!(class_order.len(), 6);
        let mut inputs: HashSet<Vec<&str>> = HashSet::new();
        for vector in class_order {
            assert!(is_permutation(&vector.input, &vector.expected));
            assert!(
                vector.input.iter().collect::<HashSet<_>>().len() == vector.input.len(),
                "{:?} 有重复的类名",
                vector.input,
            );
            assert!(
                inputs.insert(vector.input.clone()),
                "{:?} 重复",
                vector.input
            );
        }
        assert_eq!(
            class_order[0].expected,
            ["p-1", "px-3", "py-3"],
            "padding → padding-inline → padding-block",
        );
    }
}

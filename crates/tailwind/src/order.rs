//! Tailwind CSS 4.3.5 排序与比较器的 Rust 实现。
//!
//! 本模块逐条实现 `data/*.tsv` 钉住的八个判定过程：
//! `natural-compare`、`breakpoint-compare`、`breakpoint-variants`、`compare`、
//! `variant-rank`、`variant-mask`、`property-sort` 与 `rule-sort`。
//! 排序不变量（含 `Variants.compare` 的对象身份语义、BFS 属性排序键、大整数
//! 变体位掩码与自然比较）均以 135 条参考向量与全部 614 条语料条目逐项验证。

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use crate::ecma::js_parse_float;
use crate::tables::{property_order, theme, variant_order};

/// 断点比较方向：`min` / `@min` / `@` 升序，`max` / `@max` 降序。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BreakpointDirection {
    /// 升序（如 `sm` < `md` < `lg`）。
    Asc,
    /// 降序（如 `max-lg` < `max-md` < `max-sm`）。
    Desc,
}

/// 自然比较（对应 `packages/tailwindcss/src/utils/compare.ts`）。
///
/// 按 UTF-16 码元逐位比较；双方在同位置均为 ASCII 数字时消耗连续数字段，
/// 先按 JS `Number(...)`（IEEE-754 `f64`）数值差比较，差为 `0` 或 `NaN` 时再按
/// 数字串字典序比较（例如 `"0123" < "123"`，以及超出 53 位尾数精度时的 `"100…0" < "99…9"`），
/// 前缀完全一致时短串在前。
pub fn natural_compare(a: &str, z: &str) -> i32 {
    let a_units: Vec<u16> = a.encode_utf16().collect();
    let z_units: Vec<u16> = z.encode_utf16().collect();
    let a_len = a_units.len();
    let z_len = z_units.len();
    let min_len = a_len.min(z_len);

    const ZERO: u16 = b'0' as u16;
    const NINE: u16 = b'9' as u16;

    let mut i = 0;
    while i < min_len {
        let a_code = a_units[i];
        let z_code = z_units[i];
        if (ZERO..=NINE).contains(&a_code) && (ZERO..=NINE).contains(&z_code) {
            let mut a_end = i + 1;
            while a_end < a_len && (ZERO..=NINE).contains(&a_units[a_end]) {
                a_end += 1;
            }
            let mut z_end = i + 1;
            while z_end < z_len && (ZERO..=NINE).contains(&z_units[z_end]) {
                z_end += 1;
            }
            let a_digits = &a_units[i..a_end];
            let z_digits = &z_units[i..z_end];

            let a_str: String = a_digits.iter().map(|&u| char::from(u as u8)).collect();
            let z_str: String = z_digits.iter().map(|&u| char::from(u as u8)).collect();
            let a_num = a_str.parse::<f64>().unwrap_or(f64::NAN);
            let z_num = z_str.parse::<f64>().unwrap_or(f64::NAN);
            let diff = a_num - z_num;
            if diff != 0.0 && !diff.is_nan() {
                return if diff < 0.0 { -1 } else { 1 };
            }
            match a_str.cmp(&z_str) {
                Ordering::Less => return -1,
                Ordering::Greater => return 1,
                Ordering::Equal => {
                    i = a_end;
                    continue;
                }
            }
        }
        if a_code == z_code {
            i += 1;
            continue;
        }
        return i32::from(a_code) - i32::from(z_code);
    }

    (a_len as isize - z_len as isize).clamp(-1, 1) as i32
}

/// 按 JS UTF-16 码元顺序比较两个字符串。
fn cmp_js_str(a: &str, z: &str) -> Ordering {
    a.encode_utf16().cmp(z.encode_utf16())
}

/// 断点值比较（对应 `packages/tailwindcss/src/utils/compare-breakpoints.ts`）。
///
/// 先按单位或 CSS 函数名分桶；同桶内按 JS `parseFloat` 数值比较（`Asc`/`Desc`）；
/// 任一侧无法解析为有限浮点数（`NaN`）时退回字典序。
pub fn compare_breakpoints(a: &str, z: &str, direction: BreakpointDirection) -> i32 {
    if a == z {
        return 0;
    }

    let a_bucket = breakpoint_bucket(a);
    let z_bucket = breakpoint_bucket(z);
    match cmp_js_str(&a_bucket, &z_bucket) {
        Ordering::Less => return -1,
        Ordering::Greater => return 1,
        Ordering::Equal => {}
    }

    let a_num = js_parse_float(a);
    let z_num = js_parse_float(z);
    let order = match direction {
        BreakpointDirection::Asc => a_num - z_num,
        BreakpointDirection::Desc => z_num - a_num,
    };
    if order.is_nan() {
        return match cmp_js_str(a, z) {
            Ordering::Less => -1,
            Ordering::Greater | Ordering::Equal => 1,
        };
    }
    if order < 0.0 {
        -1
    } else if order > 0.0 {
        1
    } else {
        0
    }
}

/// 用于 Rust `slice::sort_by` 的严格全序断点比较。
///
/// 保持 Tailwind 4.3.5 的桶顺序与有限数值顺序，同时在同桶内将有限数值与 `NaN` 明确分区
/// （有限数值在前、`NaN` 在后），彻底消除 `0.5rem < .9rem < .rem < 0.5rem` 这类混合数值
/// 与字典序回退造成的非传递三元环，防止 `slice::sort_by` 运行期 panic。
pub(crate) fn total_cmp_breakpoints(a: &str, z: &str, direction: BreakpointDirection) -> Ordering {
    if a == z {
        return Ordering::Equal;
    }
    let a_bucket = breakpoint_bucket(a);
    let z_bucket = breakpoint_bucket(z);
    let bucket_ord = cmp_js_str(&a_bucket, &z_bucket);
    if bucket_ord != Ordering::Equal {
        return bucket_ord;
    }
    let a_num = js_parse_float(a);
    let z_num = js_parse_float(z);
    match (a_num.is_nan(), z_num.is_nan()) {
        (false, true) => Ordering::Less,
        (true, false) => Ordering::Greater,
        (true, true) => cmp_js_str(a, z),
        (false, false) => {
            if a_num == z_num {
                Ordering::Equal
            } else {
                match direction {
                    BreakpointDirection::Asc => a_num.total_cmp(&z_num),
                    BreakpointDirection::Desc => z_num.total_cmp(&a_num),
                }
            }
        }
    }
}

fn breakpoint_bucket(s: &str) -> String {
    if let Some(paren) = s.find('(') {
        s[..paren].to_owned()
    } else {
        s.chars()
            .filter(|ch| !ch.is_ascii_digit() && *ch != '.')
            .collect()
    }
}

/// 功能变体的取值种类。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum VariantValueKind {
    /// 命名值（例如 `data-open` 中的 `open`、`min-md` 中的 `md`）。
    Named,
    /// 方括号任意值（例如 `data-[state=open]`、`min-[400px]`）。
    Arbitrary,
}

/// 功能变体的值。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VariantValue {
    /// 命名或任意值。
    pub kind: VariantValueKind,
    /// 原始值文本（已去掉外层 `[...]`）。
    pub value: String,
}

/// 变体修饰符（如 `group-hover/sidebar` 中的 `sidebar`）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VariantModifier {
    /// 修饰符是否是任意值 `[...]`。
    pub arbitrary: bool,
    /// 修饰符文本。
    pub value: String,
}

/// 解析后的 Tailwind 变体节点。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
    /// 静态变体（如 `hover`、`focus`、`md`、`dark`）。
    Static {
        /// 变体根名。
        root: String,
    },
    /// 功能变体（如 `data-open`、`aria-[sort=ascending]`、`min-[400px]`、`@md/card`）。
    Functional {
        /// 变体根名（如 `data`、`aria`、`min`、`max`、`@`、`@min`、`@max`）。
        root: String,
        /// 可选取值。
        value: Option<VariantValue>,
        /// 可选修饰符（如容器名 `/sidebar`）。
        modifier: Option<VariantModifier>,
    },
    /// 复合变体（如 `group-hover/foo`、`peer-checked`、`not-hover`、`has-[h1]`、`in-focus`）。
    Compound {
        /// 复合变体根名（`not`、`group`、`peer`、`in`、`has`）。
        root: String,
        /// 内层变体（经 [`crate::utility::DesignSystem::parse_variant`] 共享缓存句柄，保持对象身份语义）。
        variant: Arc<Variant>,
        /// 可选修饰符。
        modifier: Option<VariantModifier>,
    },
    /// 任意选择器或任意 at-rule 变体（如 `[&_p]`、`[@media(width>=600px)]`）。
    Arbitrary {
        /// 去掉外层方括号后的选择器文本（下划线已还原为空格）。
        selector: String,
        /// 是否是相对任意变体（如 `has-[>img]` 中的内部片段）。
        relative: bool,
    },
}

impl Variant {
    /// 变体根名；任意变体没有根名。
    pub fn root(&self) -> Option<&str> {
        match self {
            Self::Static { root } | Self::Functional { root, .. } | Self::Compound { root, .. } => {
                Some(root.as_str())
            }
            Self::Arbitrary { .. } => None,
        }
    }
}

/// 组内自定义比较器种类（断点与容器查询组）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupCompare {
    /// 视口断点比较（查询 `--breakpoint-*`）。
    Breakpoint(BreakpointDirection),
    /// 容器断点比较（查询 `--container-*`）。
    Container(BreakpointDirection),
}

pub(crate) const COMPOUNDS_NEVER: u8 = 0;
pub(crate) const COMPOUNDS_AT_RULES: u8 = 1;
pub(crate) const COMPOUNDS_STYLE_RULES: u8 = 2;
pub(crate) const COMPOUNDS_BOTH: u8 = COMPOUNDS_AT_RULES | COMPOUNDS_STYLE_RULES;

/// 对齐 Tailwind 4.3.5 `Variants` 默认注册表的 `(compounds, compounds_with)` 位掩码。
fn default_variant_compounds(name: &str) -> (u8, u8) {
    match name {
        "*" | "**" | "first-letter" | "first-line" | "marker" | "selection" | "file"
        | "placeholder" | "backdrop" | "details-content" | "before" | "after" | "starting" => {
            (COMPOUNDS_NEVER, COMPOUNDS_NEVER)
        }
        "not" => (COMPOUNDS_STYLE_RULES, COMPOUNDS_BOTH),
        "group" | "peer" | "in" | "has" => (COMPOUNDS_STYLE_RULES, COMPOUNDS_STYLE_RULES),
        "supports" | "motion-safe" | "motion-reduce" | "contrast-more" | "contrast-less"
        | "max" | "sm" | "md" | "lg" | "xl" | "2xl" | "min" | "@max" | "@" | "@min"
        | "portrait" | "landscape" | "dark" | "print" | "forced-colors" | "inverted-colors"
        | "pointer-none" | "pointer-coarse" | "pointer-fine" | "any-pointer-none"
        | "any-pointer-coarse" | "any-pointer-fine" | "noscript" => {
            (COMPOUNDS_AT_RULES, COMPOUNDS_NEVER)
        }
        _ => (COMPOUNDS_STYLE_RULES, COMPOUNDS_NEVER),
    }
}

/// 已注册变体条目。
#[derive(Clone, Debug)]
pub struct VariantRegistration {
    /// 注册顺序（同组变体共享同一个 `order`）。
    pub order: u16,
    /// 注册种类。
    pub kind: variant_order::VariantKind,
    /// 该变体自身作为内层被复合时的规则类别位掩码（`NEVER` / `AT_RULES` / `STYLE_RULES`）。
    pub(crate) compounds: u8,
    /// 该复合父变体允许包裹的内层类别位掩码（仅 `not`/`group`/`peer`/`in`/`has` 非零）。
    pub(crate) compounds_with: u8,
}

/// Tailwind 4.3.5 变体注册表与比较器。
#[derive(Clone, Debug)]
pub struct VariantRegistry {
    entries: HashMap<String, VariantRegistration>,
    group_compare: HashMap<u16, GroupCompare>,
    breakpoints: HashMap<String, String>,
    containers: HashMap<String, String>,
    breakpoint_order: u16,
}

impl Default for VariantRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl VariantRegistry {
    /// 使用钉住的 Tailwind 4.3.5 `variant-order.tsv` 与默认 `theme.tsv` 构造注册表。
    pub fn new() -> Self {
        let mut entries = HashMap::new();
        let mut group_compare = HashMap::new();
        let mut breakpoint_order = 64u16;

        for v in variant_order::variants() {
            let (compounds, compounds_with) = default_variant_compounds(v.name);
            entries.insert(
                v.name.to_owned(),
                VariantRegistration {
                    order: v.order,
                    kind: v.kind,
                    compounds,
                    compounds_with,
                },
            );
            if let Some(group) = v.group {
                let cmp = match group {
                    "max" => GroupCompare::Breakpoint(BreakpointDirection::Desc),
                    "min" => {
                        breakpoint_order = v.order;
                        GroupCompare::Breakpoint(BreakpointDirection::Asc)
                    }
                    "@max" => GroupCompare::Container(BreakpointDirection::Desc),
                    "@" => GroupCompare::Container(BreakpointDirection::Asc),
                    _ => continue,
                };
                group_compare.insert(v.order, cmp);
            }
        }

        let mut breakpoints = HashMap::new();
        for var in theme::namespace("--breakpoint") {
            if let Some(key) = var.name.strip_prefix("--breakpoint-") {
                breakpoints.insert(key.to_owned(), var.value.to_owned());
            }
        }

        let mut containers = HashMap::new();
        for var in theme::namespace("--container") {
            if let Some(key) = var.name.strip_prefix("--container-") {
                containers.insert(key.to_owned(), var.value.to_owned());
            }
        }

        Self {
            entries,
            group_compare,
            breakpoints,
            containers,
            breakpoint_order,
        }
    }

    /// 替换主题断点映射，并同步刷新注册表中的静态断点变体（移除旧断点、注册新断点）。
    pub fn set_breakpoints(&mut self, breakpoints: HashMap<String, String>) {
        let bp_order = self.breakpoint_order;
        self.entries.retain(|_, reg| {
            !(reg.order == bp_order && reg.kind == variant_order::VariantKind::Static)
        });
        for key in breakpoints.keys() {
            self.entries.insert(
                key.clone(),
                VariantRegistration {
                    order: bp_order,
                    kind: variant_order::VariantKind::Static,
                    compounds: COMPOUNDS_AT_RULES,
                    compounds_with: COMPOUNDS_NEVER,
                },
            );
        }
        self.breakpoints = breakpoints;
    }

    /// 替换主题容器断点映射。
    pub fn set_containers(&mut self, containers: HashMap<String, String>) {
        self.containers = containers;
    }

    /// 额外注册一个静态变体到指定 `order`（例如参考向量测试里的 `zz-alpha`/`zz-beta`）。
    pub fn register_static(&mut self, name: impl Into<String>, order: u16) {
        self.entries.insert(
            name.into(),
            VariantRegistration {
                order,
                kind: variant_order::VariantKind::Static,
                compounds: COMPOUNDS_STYLE_RULES,
                compounds_with: COMPOUNDS_NEVER,
            },
        );
    }

    /// 对齐 Tailwind 4.3.5 `Variants.compoundsWith(parent, variant)`：
    /// 在变体解析期按位掩码判定复合变体 `parent_root` 能否包裹内层 `inner`。
    pub(crate) fn compounds_with(&self, parent_root: &str, inner: &Variant) -> bool {
        let Some(parent) = self.entries.get(parent_root) else {
            return false;
        };
        if parent.compounds_with == COMPOUNDS_NEVER {
            return false;
        }
        let inner_compounds = match inner {
            Variant::Arbitrary { selector, .. } => {
                if selector.starts_with('@') {
                    if selector.starts_with("@media")
                        || selector.starts_with("@supports")
                        || selector.starts_with("@container")
                    {
                        COMPOUNDS_AT_RULES
                    } else {
                        COMPOUNDS_NEVER
                    }
                } else if selector.contains("::") {
                    COMPOUNDS_NEVER
                } else {
                    COMPOUNDS_STYLE_RULES
                }
            }
            Variant::Static { root }
            | Variant::Functional { root, .. }
            | Variant::Compound { root, .. } => self
                .entries
                .get(root.as_str())
                .map_or(COMPOUNDS_NEVER, |entry| entry.compounds),
        };
        (parent.compounds_with & inner_compounds) != 0
    }

    /// 按根名查询注册项。
    pub fn get(&self, root: &str) -> Option<&VariantRegistration> {
        self.entries.get(root)
    }

    /// 查询某断点值（供测试或选择器编译读取；对齐 `Theme.resolveValue` 的 `.` → `_` 回退）。
    pub fn breakpoint_value(&self, key: &str) -> Option<&str> {
        if let Some(v) = self.breakpoints.get(key) {
            return Some(v.as_str());
        }
        if key.contains('.') {
            return self
                .breakpoints
                .get(&key.replace('.', "_"))
                .map(String::as_str);
        }
        None
    }

    /// 查询某容器断点值（对齐 `Theme.resolveValue` 的 `.` → `_` 回退）。
    pub fn container_value(&self, key: &str) -> Option<&str> {
        if let Some(v) = self.containers.get(key) {
            return Some(v.as_str());
        }
        if key.contains('.') {
            return self
                .containers
                .get(&key.replace('.', "_"))
                .map(String::as_str);
        }
        None
    }

    /// 对应 `Variants.compare(a, z)`（全部 22 步判定表）。
    ///
    /// 注意步骤 1 严格使用对象身份比较（`std::ptr::eq`），与 Tailwind 运行时一致：
    /// 同一缓存实例返回 `0`，两个不同实例但同值的 `fnamed(data, a)` 会落到步骤 22
    /// 的 `aValue < zValue ? -1 : 1` 并返回 `1`。
    pub fn compare(&self, a: Option<&Variant>, z: Option<&Variant>) -> i32 {
        match (a, z) {
            (None, None) => 0,
            (Some(a), Some(z)) if std::ptr::eq(a, z) => 0,
            (None, Some(_)) => -1,
            (Some(_), None) => 1,
            (Some(a), Some(z)) => self.compare_non_null(a, z),
        }
    }

    fn compare_non_null(&self, a: &Variant, z: &Variant) -> i32 {
        // Step 4–5: arbitrary variants
        match (a, z) {
            (Variant::Arbitrary { selector: sa, .. }, Variant::Arbitrary { selector: sz, .. }) => {
                return match cmp_js_str(sa, sz) {
                    Ordering::Less => -1,
                    Ordering::Greater | Ordering::Equal => 1,
                };
            }
            (Variant::Arbitrary { .. }, _) => return 1,
            (_, Variant::Arbitrary { .. }) => return -1,
            _ => {}
        }

        // Step 6–7: root registration order
        let a_root = a.root().unwrap_or("");
        let z_root = z.root().unwrap_or("");
        let a_order = self.entries.get(a_root).map_or(u16::MAX, |e| e.order);
        let z_order = self.entries.get(z_root).map_or(u16::MAX, |e| e.order);
        let ordered_by_variant = i32::from(a_order) - i32::from(z_order);
        if ordered_by_variant != 0 {
            return ordered_by_variant.signum();
        }

        // Step 8–12: both compound
        if let (
            Variant::Compound {
                variant: av,
                modifier: am,
                ..
            },
            Variant::Compound {
                variant: zv,
                modifier: zm,
                ..
            },
        ) = (a, z)
        {
            // 内层直接走 `compare`，依赖 `DesignSystem::parse_variant` 共享同一 `Arc<Variant>`
            // 来满足 Tailwind 运行时的对象身份语义（`av === zv` 返回 0）。
            let inner_order = self.compare(Some(av.as_ref()), Some(zv.as_ref()));
            if inner_order != 0 {
                return inner_order.signum();
            }
            return match (am, zm) {
                (Some(am), Some(zm)) => match cmp_js_str(&am.value, &zm.value) {
                    Ordering::Less => -1,
                    Ordering::Greater | Ordering::Equal => 1,
                },
                (Some(_), None) => 1,
                (None, Some(_)) => -1,
                (None, None) => 0,
            };
        }

        // Step 13–14: group compare function (breakpoints / containers)
        if let Some(&group_cmp) = self.group_compare.get(&a_order) {
            return self.compare_group(a, z, group_cmp);
        }

        // Step 15–16: root name differs
        if a_root != z_root {
            return match cmp_js_str(a_root, z_root) {
                Ordering::Less => -1,
                Ordering::Greater | Ordering::Equal => 1,
            };
        }

        // Step 17–22: functional values
        let a_val = match a {
            Variant::Functional { value, .. } => value.as_ref(),
            _ => None,
        };
        let z_val = match z {
            Variant::Functional { value, .. } => value.as_ref(),
            _ => None,
        };
        let Some(av) = a_val else {
            return -1;
        };
        let Some(zv) = z_val else {
            return 1;
        };
        if av.kind == VariantValueKind::Arbitrary && zv.kind != VariantValueKind::Arbitrary {
            return 1;
        }
        if av.kind != VariantValueKind::Arbitrary && zv.kind == VariantValueKind::Arbitrary {
            return -1;
        }
        match cmp_js_str(&av.value, &zv.value) {
            Ordering::Less => -1,
            Ordering::Greater | Ordering::Equal => 1,
        }
    }

    /// 对应 `compareBreakpointVariants`（`breakpoint-variants` 判定表）。
    pub fn compare_breakpoint_variants(&self, a: &Variant, z: &Variant) -> Option<i32> {
        let a_order = self.entries.get(a.root()?)?.order;
        let group_cmp = *self.group_compare.get(&a_order)?;
        if std::ptr::eq(a, z) {
            return Some(0);
        }
        Some(self.compare_group(a, z, group_cmp))
    }

    fn compare_group(&self, a: &Variant, z: &Variant, group_cmp: GroupCompare) -> i32 {
        if std::ptr::eq(a, z) {
            return 0;
        }
        let (direction, a_val, z_val) = match group_cmp {
            GroupCompare::Breakpoint(dir) => (
                dir,
                self.resolve_breakpoint_str(a),
                self.resolve_breakpoint_str(z),
            ),
            GroupCompare::Container(dir) => (
                dir,
                self.resolve_container_str(a),
                self.resolve_container_str(z),
            ),
        };
        let Some(av) = a_val else {
            return match direction {
                BreakpointDirection::Asc => -1,
                BreakpointDirection::Desc => 1,
            };
        };
        let Some(zv) = z_val else {
            return match direction {
                BreakpointDirection::Asc => 1,
                BreakpointDirection::Desc => -1,
            };
        };
        compare_breakpoints(av, zv, direction)
    }

    /// 供 `slice::sort_by` 使用的严格弱序变体比较器。
    ///
    /// 在保留 Tailwind 4.3.5 变体排序规则的同时，消除 `compare` 在相同值、双 `None`
    /// 或 `NaN` 断点上的非反对称与非传递环，保证排序在任意输入下都不会触发 panic。
    pub(crate) fn total_cmp_for_sort(&self, a: Option<&Variant>, z: Option<&Variant>) -> Ordering {
        match (a, z) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(a), Some(z)) => {
                if std::ptr::eq(a, z) {
                    return Ordering::Equal;
                }
                self.total_cmp_non_null(a, z)
            }
        }
    }

    fn total_cmp_non_null(&self, a: &Variant, z: &Variant) -> Ordering {
        match (a, z) {
            (Variant::Arbitrary { selector: sa, .. }, Variant::Arbitrary { selector: sz, .. }) => {
                return cmp_js_str(sa, sz);
            }
            (Variant::Arbitrary { .. }, _) => return Ordering::Greater,
            (_, Variant::Arbitrary { .. }) => return Ordering::Less,
            _ => {}
        }

        let a_root = a.root().unwrap_or("");
        let z_root = z.root().unwrap_or("");
        let a_order = self.entries.get(a_root).map_or(u16::MAX, |e| e.order);
        let z_order = self.entries.get(z_root).map_or(u16::MAX, |e| e.order);
        let by_order = a_order.cmp(&z_order);
        if by_order != Ordering::Equal {
            return by_order;
        }

        match (a, z) {
            (
                Variant::Compound {
                    variant: av,
                    modifier: am,
                    ..
                },
                Variant::Compound {
                    variant: zv,
                    modifier: zm,
                    ..
                },
            ) => {
                let inner = self.total_cmp_for_sort(Some(av.as_ref()), Some(zv.as_ref()));
                if inner != Ordering::Equal {
                    return inner;
                }
                return match (am, zm) {
                    (None, None) => Ordering::Equal,
                    (None, Some(_)) => Ordering::Less,
                    (Some(_), None) => Ordering::Greater,
                    (Some(am), Some(zm)) => cmp_js_str(&am.value, &zm.value),
                };
            }
            (Variant::Compound { .. }, _) => return Ordering::Less,
            (_, Variant::Compound { .. }) => return Ordering::Greater,
            _ => {}
        }

        if let Some(&group_cmp) = self.group_compare.get(&a_order) {
            let (direction, a_val, z_val) = match group_cmp {
                GroupCompare::Breakpoint(dir) => (
                    dir,
                    self.resolve_breakpoint_str(a),
                    self.resolve_breakpoint_str(z),
                ),
                GroupCompare::Container(dir) => (
                    dir,
                    self.resolve_container_str(a),
                    self.resolve_container_str(z),
                ),
            };
            return match (a_val, z_val) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => match direction {
                    BreakpointDirection::Asc => Ordering::Less,
                    BreakpointDirection::Desc => Ordering::Greater,
                },
                (Some(_), None) => match direction {
                    BreakpointDirection::Asc => Ordering::Greater,
                    BreakpointDirection::Desc => Ordering::Less,
                },
                (Some(av), Some(zv)) => total_cmp_breakpoints(av, zv, direction),
            };
        }

        let by_root = cmp_js_str(a_root, z_root);
        if by_root != Ordering::Equal {
            return by_root;
        }

        let a_val = match a {
            Variant::Functional { value, .. } => value.as_ref(),
            _ => None,
        };
        let z_val = match z {
            Variant::Functional { value, .. } => value.as_ref(),
            _ => None,
        };
        match (a_val, z_val) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(av), Some(zv)) => {
                let kind_rank = |k: &VariantValueKind| match k {
                    VariantValueKind::Named => 0u8,
                    VariantValueKind::Arbitrary => 1u8,
                };
                kind_rank(&av.kind)
                    .cmp(&kind_rank(&zv.kind))
                    .then_with(|| cmp_js_str(&av.value, &zv.value))
            }
        }
    }

    /// 解析断点变体对应的 CSS 宽度字符串（如 `md` / `min-md` -> `"48rem"`，`min-[400px]` -> `"400px"`）。
    pub fn resolve_breakpoint_str<'a>(&'a self, v: &'a Variant) -> Option<&'a str> {
        match v {
            Variant::Static { root } => self.breakpoints.get(root.as_str()).map(String::as_str),
            Variant::Functional {
                root,
                value: Some(val),
                modifier: None,
            } if root == "min" || root == "max" => {
                let resolved = match val.kind {
                    VariantValueKind::Arbitrary => val.value.as_str(),
                    VariantValueKind::Named => self.breakpoint_value(&val.value)?,
                };
                (!resolved.is_empty() && !resolved.contains("var(")).then_some(resolved)
            }
            _ => None,
        }
    }

    /// 解析容器断点变体对应的 CSS 宽度字符串（如 `@md` -> `"28rem"`，`@min-[400px]` -> `"400px"`）。
    pub fn resolve_container_str<'a>(&'a self, v: &'a Variant) -> Option<&'a str> {
        match v {
            Variant::Functional {
                root,
                value: Some(val),
                ..
            } if root == "@" || root == "@min" || root == "@max" => {
                let resolved = match val.kind {
                    VariantValueKind::Arbitrary => val.value.as_str(),
                    VariantValueKind::Named => self.container_value(&val.value)?,
                };
                (!resolved.is_empty() && !resolved.contains("var(")).then_some(resolved)
            }
            _ => None,
        }
    }
}

/// Tailwind 编译产出的最小 AST 节点（供 `property-sort` BFS 计算与规则拼装共用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AstNode {
    /// 单条 CSS 声明；`value == None` 对应 JS 的 `undefined`（`property-sort` 跳过）。
    Declaration {
        /// 属性名。
        property: String,
        /// 属性值；`Some("")` 合法并计入 `count`，`None` 跳过。
        value: Option<String>,
        /// 是否 `!important`。
        important: bool,
    },
    /// 嵌套样式规则（如 `:where(& > :not(:last-child))`）。
    Rule {
        /// 选择器文本。
        selector: String,
        /// 子节点。
        nodes: Vec<AstNode>,
    },
    /// 嵌套 at-rule（如 `@media`、`@supports`、`@container`）。
    AtRule {
        /// 含 `@` 前缀的规则名（如 `"@media"`）。
        name: String,
        /// 规则参数（如 `"(min-width: 48rem)"`）。
        params: String,
        /// 子节点。
        nodes: Vec<AstNode>,
    },
    /// 提升到样式表顶层的 `@property` 等节点（`property-sort` 忽略此种类）。
    AtRoot {
        /// 提升到顶层的子节点。
        nodes: Vec<AstNode>,
    },
}

impl AstNode {
    /// 构造普通声明节点。
    pub fn decl(property: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Declaration {
            property: property.into(),
            value: Some(value.into()),
            important: false,
        }
    }

    /// 构造值为 `None`（JS `undefined`）的声明节点。
    pub fn empty_decl(property: impl Into<String>) -> Self {
        Self::Declaration {
            property: property.into(),
            value: None,
            important: false,
        }
    }

    /// 构造嵌套规则节点。
    pub fn rule(selector: impl Into<String>, nodes: Vec<AstNode>) -> Self {
        Self::Rule {
            selector: selector.into(),
            nodes,
        }
    }

    /// 构造嵌套 at-rule 节点。
    pub fn at_rule(
        name: impl Into<String>,
        params: impl Into<String>,
        nodes: Vec<AstNode>,
    ) -> Self {
        Self::AtRule {
            name: name.into(),
            params: params.into(),
            nodes,
        }
    }

    /// 构造 `at-root` 节点。
    pub fn at_root(nodes: Vec<AstNode>) -> Self {
        Self::AtRoot { nodes }
    }
}

/// 一条规则的属性排序键（对应 `compile.ts` 的 `getPropertySort`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PropertySort {
    /// 升序去重后的全局属性顺序下标。
    pub order: Vec<u16>,
    /// 有效声明条数（含 `--tw-sort` 本身，排除 `value == None`）。
    pub count: usize,
}

/// 按 `rule-sort.tsv` 的 `property-sort` 判定表做 BFS，计算规则的属性排序键。
pub fn compute_property_sort(nodes: &[AstNode]) -> PropertySort {
    let mut order = BTreeSet::new();
    let mut count = 0usize;
    let mut seen_tw_sort = false;
    let mut queue: VecDeque<&AstNode> = nodes.iter().collect();

    while let Some(node) = queue.pop_front() {
        match node {
            AstNode::Declaration {
                property, value, ..
            } => {
                let Some(val) = value else {
                    continue;
                };
                count += 1;
                if seen_tw_sort {
                    continue;
                }
                if property == "--tw-sort"
                    && let Some(idx) = property_order::index_of(val)
                {
                    order.insert(idx);
                    seen_tw_sort = true;
                    continue;
                }
                if let Some(idx) = property_order::index_of(property) {
                    order.insert(idx);
                }
            }
            AstNode::Rule { nodes, .. } | AstNode::AtRule { nodes, .. } => {
                for child in nodes {
                    queue.push_back(child);
                }
            }
            AstNode::AtRoot { .. } => {}
        }
    }

    PropertySort {
        order: order.into_iter().collect(),
        count,
    }
}

/// 任意位宽的变体位掩码（等价于 Tailwind `compile.ts` 中的 `BigInt` `1n << BigInt(rank)`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariantMask {
    /// 小端字序：`words[0]` 存 bit 0..64；去掉尾部全零字以保持唯一规范表示。
    words: Vec<u64>,
}

impl VariantMask {
    /// 全零掩码（无变体）。
    pub const fn empty() -> Self {
        Self { words: Vec::new() }
    }

    /// 置位第 `bit` 位。
    pub fn set_bit(&mut self, bit: usize) {
        let word = bit / 64;
        let offset = bit % 64;
        if word >= self.words.len() {
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1u64 << offset;
    }

    /// 掩码是否为全零。
    pub fn is_zero(&self) -> bool {
        self.words.is_empty()
    }
}

impl Ord for VariantMask {
    fn cmp(&self, other: &Self) -> Ordering {
        self.words.len().cmp(&other.words.len()).then_with(|| {
            for (a, b) in self.words.iter().rev().zip(other.words.iter().rev()) {
                match a.cmp(b) {
                    Ordering::Equal => continue,
                    ord => return ord,
                }
            }
            Ordering::Equal
        })
    }
}

impl PartialOrd for VariantMask {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// 规则级联排序键（对应 `rule-sort.tsv` 的 `rule-sort` 判定表）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleSortKey {
    /// 变体位掩码。
    pub variant_mask: VariantMask,
    /// 属性排序键。
    pub properties: PropertySort,
    /// 原始候选类名。
    pub candidate: String,
}

/// 比较两条规则的排序键（对应 `compile.ts` 的排序器）。
///
/// 依次比较：
/// 1. 变体位掩码升序；
/// 2. 属性顺序数组逐位升序（缺位视作 `+∞` 排在后面）；
/// 3. 声明条数降序（声明更多者排在前面，允许更细粒度工具覆盖）；
/// 4. 原始候选名 `natural_compare` 升序。
pub fn compare_rule_sort(a: &RuleSortKey, z: &RuleSortKey) -> Ordering {
    match a.variant_mask.cmp(&z.variant_mask) {
        Ordering::Equal => {}
        ord => return ord,
    }

    let mut offset = 0usize;
    while offset < a.properties.order.len()
        && offset < z.properties.order.len()
        && a.properties.order[offset] == z.properties.order[offset]
    {
        offset += 1;
    }
    let a_prop = a.properties.order.get(offset).copied().map(u32::from);
    let z_prop = z.properties.order.get(offset).copied().map(u32::from);
    match (a_prop, z_prop) {
        (Some(ap), Some(zp)) if ap != zp => return ap.cmp(&zp),
        (Some(_), None) => return Ordering::Less,
        (None, Some(_)) => return Ordering::Greater,
        _ => {}
    }

    // 声明数降序：`z.count - a.count`
    match z.properties.count.cmp(&a.properties.count) {
        Ordering::Equal => {}
        ord => return ord,
    }

    natural_compare(&a.candidate, &z.candidate).cmp(&0)
}

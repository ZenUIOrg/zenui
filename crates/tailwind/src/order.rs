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

fn breakpoint_tier(n: f64, direction: BreakpointDirection) -> u8 {
    if n.is_nan() {
        3
    } else if n.is_finite() {
        1
    } else {
        match (direction, n.is_sign_negative()) {
            (BreakpointDirection::Asc, true) | (BreakpointDirection::Desc, false) => 0,
            (BreakpointDirection::Asc, false) | (BreakpointDirection::Desc, true) => 2,
        }
    }
}

/// 用于 Rust `slice::sort_by` 的严格全序断点比较。
///
/// 在同桶内按 4 层严格分区（`Asc`：`-Inf` < 有限值 < `+Inf` < `NaN`；`Desc`：`+Inf` < 有限值 < `-Inf` < `NaN`）：
/// 有限值将 `-0.0` 归零后按数值排序，同号无穷大与 `NaN` 均按升序 UTF-16 字典序破平（对齐 Tailwind `Ne` 的
/// `Infinity - Infinity => NaN` 回退），同时彻底消除 `0.5rem < .9rem < .rem < 0.5rem` 等非传递环。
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
    let a_tier = breakpoint_tier(a_num, direction);
    let z_tier = breakpoint_tier(z_num, direction);
    if a_tier != z_tier {
        return a_tier.cmp(&z_tier);
    }
    if a_tier == 1 {
        let a_norm = if a_num == 0.0 { 0.0 } else { a_num };
        let z_norm = if z_num == 0.0 { 0.0 } else { z_num };
        match direction {
            BreakpointDirection::Asc => a_norm.total_cmp(&z_norm),
            BreakpointDirection::Desc => z_norm.total_cmp(&a_norm),
        }
    } else {
        cmp_js_str(a, z)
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

impl Drop for Variant {
    fn drop(&mut self) {
        let mut cur = match self {
            Self::Compound { variant, .. } => std::mem::replace(
                variant,
                Arc::new(Self::Static {
                    root: String::new(),
                }),
            ),
            _ => return,
        };
        while let Ok(mut inner) = Arc::try_unwrap(cur) {
            cur = match &mut inner {
                Self::Compound { variant, .. } => std::mem::replace(
                    variant,
                    Arc::new(Self::Static {
                        root: String::new(),
                    }),
                ),
                _ => break,
            };
        }
    }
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

/// 变体注册条目的语义归属（区分内建变体、主题 `--breakpoint-*` 静态断点与测试/API 自定义静态变体）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VariantOwner {
    Builtin,
    ThemeBreakpoint(String),
    CustomStatic,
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
    /// 该条目的当前语义归属，避免把主题断点查询（`min-*`/`max-*`）与静态断点所有权混为一谈。
    pub(crate) owner: VariantOwner,
}

/// 按 Tailwind 4.3.5 `Variants` 精确语义（`set`/`group`/`nextOrder`）顺序构建注册表。
struct VariantsBuilder {
    entries: HashMap<String, VariantRegistration>,
    group_compare: HashMap<u16, GroupCompare>,
    group_order: Option<u16>,
    last_order: u16,
}

impl VariantsBuilder {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            group_compare: HashMap::new(),
            group_order: None,
            last_order: 0,
        }
    }

    fn next_order(&self) -> u16 {
        self.group_order.unwrap_or(self.last_order + 1)
    }

    fn group<F: FnOnce(&mut Self)>(&mut self, cmp: GroupCompare, f: F) {
        let ord = self.next_order();
        self.group_order = Some(ord);
        self.group_compare.insert(ord, cmp);
        f(self);
        self.group_order = None;
    }

    /// 对齐 Tailwind 4.3.5 `Variants.set`：同名条目已存在时覆写 `kind`/`compounds`/`owner`
    /// 并保留原 `order` 与 `compounds_with`（不推进 `last_order`）；新条目按显式顺序或 `next_order()` 入表。
    fn set(
        &mut self,
        name: String,
        kind: variant_order::VariantKind,
        compounds: u8,
        compounds_with: u8,
        owner: VariantOwner,
        explicit_order: Option<u16>,
    ) {
        if let Some(existing) = self.entries.get_mut(&name) {
            existing.kind = kind;
            existing.compounds = compounds;
            existing.owner = owner;
            return;
        }
        let order = match explicit_order {
            Some(ord) => ord,
            None => {
                self.last_order = self.next_order();
                self.last_order
            }
        };
        self.entries.insert(
            name,
            VariantRegistration {
                order,
                kind,
                compounds,
                compounds_with,
                owner,
            },
        );
    }

    fn register_builtin(&mut self, v: &variant_order::Variant) {
        let (compounds, compounds_with) = default_variant_compounds(v.name);
        self.set(
            v.name.to_owned(),
            v.kind,
            compounds,
            compounds_with,
            VariantOwner::Builtin,
            None,
        );
    }
}

/// Tailwind 4.3.5 变体注册表与比较器。
#[derive(Clone, Debug)]
pub struct VariantRegistry {
    entries: HashMap<String, VariantRegistration>,
    group_compare: HashMap<u16, GroupCompare>,
    breakpoints: HashMap<String, String>,
    containers: HashMap<String, String>,
    custom_statics: Vec<(String, u16)>,
}

impl Default for VariantRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl VariantRegistry {
    /// 使用钉住的 Tailwind 4.3.5 `variant-order.tsv` 与默认 `theme.tsv` 构造注册表。
    pub fn new() -> Self {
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

        let mut registry = Self {
            entries: HashMap::new(),
            group_compare: HashMap::new(),
            breakpoints,
            containers,
            custom_statics: Vec::new(),
        };
        registry.rebuild_entries();
        registry
    }

    /// 按 Tailwind 4.3.5 `createVariants` 精确阶段重放注册顺序：
    /// 1. 断点前内建变体（`order < 63`）；
    /// 2. `max` 降序断点组；
    /// 3. 主题 `--breakpoint-*` 静态断点与 `min` 升序断点组（后注册的 `min` 胜过同名 `--breakpoint-min`）；
    /// 4. `@max` 降序容器组；
    /// 5. `@`/`@min` 升序容器组；
    /// 6. 断点后内建变体（`portrait`..=`noscript`，后注册内建恢复自身语义并保留 `Variants.set` 既有 `order`）；
    /// 7. 通过 [`Self::register_static`] 追加的自定义静态变体。
    fn rebuild_entries(&mut self) {
        let mut b = VariantsBuilder::new();
        for v in variant_order::variants() {
            if v.order < 63 {
                b.register_builtin(v);
            }
        }
        b.group(GroupCompare::Breakpoint(BreakpointDirection::Desc), |b| {
            b.set(
                "max".to_owned(),
                variant_order::VariantKind::Functional,
                COMPOUNDS_AT_RULES,
                COMPOUNDS_NEVER,
                VariantOwner::Builtin,
                None,
            );
        });
        b.group(GroupCompare::Breakpoint(BreakpointDirection::Asc), |b| {
            // 对齐 `Theme.namespace("--breakpoint")`：`--breakpoint--foo` 映射为静态变体 `--foo`。
            for (k, val) in &self.breakpoints {
                let variant_name = if k.starts_with('-') {
                    format!("-{k}")
                } else {
                    k.clone()
                };
                b.set(
                    variant_name,
                    variant_order::VariantKind::Static,
                    COMPOUNDS_AT_RULES,
                    COMPOUNDS_NEVER,
                    VariantOwner::ThemeBreakpoint(val.clone()),
                    None,
                );
            }
            b.set(
                "min".to_owned(),
                variant_order::VariantKind::Functional,
                COMPOUNDS_AT_RULES,
                COMPOUNDS_NEVER,
                VariantOwner::Builtin,
                None,
            );
        });
        b.group(GroupCompare::Container(BreakpointDirection::Desc), |b| {
            b.set(
                "@max".to_owned(),
                variant_order::VariantKind::Functional,
                COMPOUNDS_AT_RULES,
                COMPOUNDS_NEVER,
                VariantOwner::Builtin,
                None,
            );
        });
        b.group(GroupCompare::Container(BreakpointDirection::Asc), |b| {
            for root in ["@", "@min"] {
                b.set(
                    root.to_owned(),
                    variant_order::VariantKind::Functional,
                    COMPOUNDS_AT_RULES,
                    COMPOUNDS_NEVER,
                    VariantOwner::Builtin,
                    None,
                );
            }
        });
        for v in variant_order::variants() {
            if v.order >= 67 {
                b.register_builtin(v);
            }
        }
        for (name, order) in &self.custom_statics {
            b.set(
                name.clone(),
                variant_order::VariantKind::Static,
                COMPOUNDS_STYLE_RULES,
                COMPOUNDS_NEVER,
                VariantOwner::CustomStatic,
                Some(*order),
            );
        }
        self.entries = b.entries;
        self.group_compare = b.group_compare;
    }

    /// 替换主题断点映射，并按 Tailwind 4.3.5 注册阶段幂等重建变体注册表。
    ///
    /// 仅在断点组之前注册的内建变体（如 `before`/`after`/`hover`/`max`）会被同名 `--breakpoint-*`
    /// 覆写为静态 `@media` 断点且保留原注册顺序；断点组之后注册的 `min`、`@*`、`ltr`/`rtl`、`dark`、
    /// `starting`、`inverted-colors`、`noscript` 等保留内建语义，同时同名 `--breakpoint-*` 仍可用于
    /// `min-*`/`max-*` 与同组排序比较。
    pub fn set_breakpoints(&mut self, breakpoints: HashMap<String, String>) {
        self.breakpoints = breakpoints;
        self.rebuild_entries();
    }

    /// 替换主题容器断点映射。
    pub fn set_containers(&mut self, containers: HashMap<String, String>) {
        self.containers = containers;
    }

    /// 额外注册一个静态变体到指定 `order`（例如参考向量测试里的 `zz-alpha`/`zz-beta`）。
    ///
    /// 对齐 Tailwind 4.3.5 `Variants.static`：若同名变体已存在，则保留其既有 `order` 与 `compounds_with`，
    /// 仅把种类与语义归属切换为自定义静态变体（不移除主题断点表供 `min-*`/`max-*` 查询）。
    pub fn register_static(&mut self, name: impl Into<String>, order: u16) {
        let name = name.into();
        if !self.custom_statics.iter().any(|(k, _)| k == &name) {
            self.custom_statics.push((name.clone(), order));
        }
        if let Some(existing) = self.entries.get_mut(&name) {
            existing.kind = variant_order::VariantKind::Static;
            existing.compounds = COMPOUNDS_STYLE_RULES;
            existing.owner = VariantOwner::CustomStatic;
        } else {
            self.entries.insert(
                name,
                VariantRegistration {
                    order,
                    kind: variant_order::VariantKind::Static,
                    compounds: COMPOUNDS_STYLE_RULES,
                    compounds_with: COMPOUNDS_NEVER,
                    owner: VariantOwner::CustomStatic,
                },
            );
        }
    }

    /// 对齐 Tailwind 4.3.5 `Variants.compoundsWith(parent, variant)`：
    /// 在变体解析期按位掩码判定复合变体 `parent_root` 能否包裹内层 `inner`。
    pub(crate) fn compounds_with(&self, parent_root: &str, inner: &Variant) -> bool {
        let Some(parent) = self.entries.get(parent_root) else {
            return false;
        };
        if parent.kind != variant_order::VariantKind::Compound
            || parent.compounds_with == COMPOUNDS_NEVER
        {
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

    /// 若 `root` 当前在注册表中由主题 `--breakpoint-*` 静态断点生效（未被后注册内建变体或自定义静态变体覆写），
    /// 返回其断点宽度字符串；否则返回 `None`。
    pub fn static_breakpoint_value(&self, root: &str) -> Option<&str> {
        match self.entries.get(root) {
            Some(VariantRegistration {
                kind: variant_order::VariantKind::Static,
                owner: VariantOwner::ThemeBreakpoint(val),
                ..
            }) => Some(val.as_str()),
            _ => None,
        }
    }

    pub(crate) fn is_builtin_static(&self, root: &str) -> bool {
        self.entries.get(root).is_some_and(|e| {
            e.kind == variant_order::VariantKind::Static && e.owner == VariantOwner::Builtin
        })
    }

    pub(crate) fn is_custom_static(&self, root: &str) -> bool {
        self.entries.get(root).is_some_and(|e| {
            e.kind == variant_order::VariantKind::Static && e.owner == VariantOwner::CustomStatic
        })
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
    /// 与纯键函数 `variant_key` 同构：对 `Variants.compare` 返回 `+1`/`-1` 的非反对称分支按 `ptr_ids`
    /// 缓存插入序破平（`+1` 保持插入序、`-1` 反序），对返回 `0` 的分支（同指针、双无修饰复合、同值有限断点）
    /// 保持 `Ordering::Equal`；先判 `group_compare` 再比根名最后解构同根复合/功能变体，消除任何传递环。
    pub(crate) fn total_cmp_for_sort(
        &self,
        a: Option<&Variant>,
        z: Option<&Variant>,
        ptr_ids: &HashMap<*const Variant, usize>,
    ) -> Ordering {
        match (a, z) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(a), Some(z)) => {
                if std::ptr::eq(a, z) {
                    return Ordering::Equal;
                }
                self.total_cmp_non_null(a, z, ptr_ids)
            }
        }
    }

    fn total_cmp_non_null(
        &self,
        a: &Variant,
        z: &Variant,
        ptr_ids: &HashMap<*const Variant, usize>,
    ) -> Ordering {
        let ptr_id = |v: &Variant| -> usize {
            ptr_ids
                .get(&std::ptr::from_ref(v))
                .copied()
                .unwrap_or(usize::MAX)
        };

        match (a, z) {
            (Variant::Arbitrary { selector: sa, .. }, Variant::Arbitrary { selector: sz, .. }) => {
                return cmp_js_str(sa, sz).then_with(|| ptr_id(a).cmp(&ptr_id(z)));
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
                (None, None) => match direction {
                    BreakpointDirection::Asc => ptr_id(z).cmp(&ptr_id(a)),
                    BreakpointDirection::Desc => ptr_id(a).cmp(&ptr_id(z)),
                },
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
                let inner = self.total_cmp_for_sort(Some(av.as_ref()), Some(zv.as_ref()), ptr_ids);
                if inner != Ordering::Equal {
                    return inner;
                }
                return match (am, zm) {
                    (None, None) => Ordering::Equal,
                    (None, Some(_)) => Ordering::Less,
                    (Some(_), None) => Ordering::Greater,
                    (Some(am), Some(zm)) => {
                        cmp_js_str(&am.value, &zm.value).then_with(|| ptr_id(a).cmp(&ptr_id(z)))
                    }
                };
            }
            (Variant::Compound { .. }, _) => return Ordering::Greater,
            (_, Variant::Compound { .. }) => return Ordering::Less,
            _ => {}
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
            (None, None) => ptr_id(z).cmp(&ptr_id(a)),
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
                    .then_with(|| ptr_id(a).cmp(&ptr_id(z)))
            }
        }
    }

    /// 按 Tailwind 4.3.5 断点比较器规则解析变体对应的 CSS 宽度字符串（如 `md` / `min-md` -> `"48rem"`，`min-[400px]` -> `"400px"`）。
    ///
    /// 对齐上游 `m`：`Static` 直接查 `--breakpoint-*`（不过滤空串/`var(` 也不要求静态断点所有权，供同组排序复用；
    /// 判定静态断点下沉请用 [`Self::static_breakpoint_value`]）；`Functional` 不按根名过滤（兼容 `--breakpoint-@` 等同组冲突），
    /// 要求无修饰符且值非空、不含 `var(`。
    pub fn resolve_breakpoint_str<'a>(&'a self, v: &'a Variant) -> Option<&'a str> {
        match v {
            Variant::Static { root } => self.breakpoint_value(root),
            Variant::Functional {
                value: Some(val),
                modifier: None,
                ..
            } => {
                let resolved = match val.kind {
                    VariantValueKind::Arbitrary => val.value.as_str(),
                    VariantValueKind::Named => self.breakpoint_value(&val.value)?,
                };
                (!resolved.is_empty() && !resolved.contains("var(")).then_some(resolved)
            }
            _ => None,
        }
    }

    /// 按 Tailwind 4.3.5 容器比较器规则解析功能变体对应的 CSS 宽度字符串（如 `@md` -> `"28rem"`，`@min-[400px]` -> `"400px"`）。
    ///
    /// 与上游一致仅匹配携带值的 `Functional` 变体且不按根名过滤，值非空且不含 `var(` 时返回宽度串。
    pub fn resolve_container_str<'a>(&'a self, v: &'a Variant) -> Option<&'a str> {
        match v {
            Variant::Functional {
                value: Some(val), ..
            } => {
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

/// 自定义工具 AST 允许的最大嵌套层数（防止外部构造超深 AST 触发栈溢出）。
pub(crate) const MAX_CUSTOM_UTILITY_AST_DEPTH: usize = 64;

/// 自定义工具 AST 允许的最大节点总数（防止外部构造超大 AST 放大编译内存）。
pub(crate) const MAX_CUSTOM_UTILITY_AST_NODES: usize = 4_096;

impl Drop for AstNode {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Rule { nodes, .. } | Self::AtRule { nodes, .. } | Self::AtRoot { nodes } => {
                stack.append(nodes);
            }
            Self::Declaration { .. } => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Rule { nodes, .. } | Self::AtRule { nodes, .. } | Self::AtRoot { nodes } => {
                    stack.append(nodes);
                }
                Self::Declaration { .. } => {}
            }
        }
    }
}

impl AstNode {
    /// 迭代校验 AST 列表的嵌套深度与总节点数是否在安全预算内（O(1) 调用栈）。
    pub(crate) fn within_bounds(nodes: &[Self], max_depth: usize, max_nodes: usize) -> bool {
        let mut stack: Vec<(&Self, usize)> = Vec::with_capacity(nodes.len().min(64));
        for node in nodes {
            stack.push((node, 1));
        }
        let mut visited = 0usize;
        while let Some((node, depth)) = stack.pop() {
            if depth > max_depth {
                return false;
            }
            visited += 1;
            if visited > max_nodes {
                return false;
            }
            match node {
                Self::Declaration { .. } => {}
                Self::Rule { nodes, .. } | Self::AtRule { nodes, .. } | Self::AtRoot { nodes } => {
                    for child in nodes {
                        stack.push((child, depth + 1));
                    }
                }
            }
        }
        true
    }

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

//! 受限与完整 CSS 选择器 AST 与特异性结构。

use std::collections::HashSet;
use std::ops::Add;

/// CSS 特异性 `(a, b, c)`：ID、类/属性/伪类、元素/伪元素。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Specificity {
    /// ID 选择器计数（a）。
    pub id: u16,
    /// 类、属性与伪类选择器计数（b）。
    pub class: u16,
    /// 元素类型与伪元素选择器计数（c）。
    pub element: u16,
}

impl Specificity {
    /// 零特异性 `(0, 0, 0)`。
    pub const ZERO: Self = Self::new(0, 0, 0);
    /// 单个 ID 选择器 `(1, 0, 0)`。
    pub const ID: Self = Self::new(1, 0, 0);
    /// 单个类/属性/伪类选择器 `(0, 1, 0)`。
    pub const CLASS: Self = Self::new(0, 1, 0);
    /// 单个元素/伪元素选择器 `(0, 0, 1)`。
    pub const ELEMENT: Self = Self::new(0, 0, 1);

    /// 构造特异性三元组。
    pub const fn new(id: u16, class: u16, element: u16) -> Self {
        Self { id, class, element }
    }

    /// 转为数组 `[a, b, c]`，与语料 `specificity` 字段一致。
    pub const fn as_array(self) -> [u16; 3] {
        [self.id, self.class, self.element]
    }
}

impl Add for Specificity {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            id: self.id.saturating_add(rhs.id),
            class: self.class.saturating_add(rhs.class),
            element: self.element.saturating_add(rhs.element),
        }
    }
}

/// 选择器解析档位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SelectorProfile {
    /// ZenUI 生产作者面子集：拒绝不支持的元素、伪元素与嵌套选择器。
    Restricted,
    /// 完整 CSS 级联档位：接受语料中的 HTML 标签、通用伪类与相对 `:has()`。
    FullCascade,
}

/// 逗号分隔的选择器列表。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SelectorList {
    /// 列表中的复杂选择器，至少一项。
    pub selectors: Vec<ComplexSelector>,
}

impl SelectorList {
    /// 列表中的最高特异性。
    pub fn max_specificity(&self) -> Specificity {
        self.selectors
            .iter()
            .map(ComplexSelector::specificity)
            .max()
            .unwrap_or(Specificity::ZERO)
    }

    /// 收集列表中所有类选择器声明的 class hook（按首次出现去重）。
    pub fn collect_class_hooks(&self, out: &mut Vec<String>) {
        let mut seen: HashSet<String> = out.iter().cloned().collect();
        self.collect_class_hooks_into(out, &mut seen);
    }

    /// 复用调用方去重集合将列表中所有类选择器声明的 class hook 追加至 `out`（按首次出现去重）。
    pub fn collect_class_hooks_into(&self, out: &mut Vec<String>, seen: &mut HashSet<String>) {
        for selector in &self.selectors {
            selector.collect_class_hooks_into(out, seen);
        }
    }
}

/// 组合符连接的复合选择器链（从左到右存储；最右侧是匹配主体）。
pub struct ComplexSelector {
    /// 最左侧的复合选择器。
    pub head: CompoundSelector,
    /// 后续的（组合符，复合选择器）段。
    pub tail: Vec<(Combinator, CompoundSelector)>,
}

impl ComplexSelector {
    /// 匹配主体（最右侧的复合选择器）。
    pub fn subject(&self) -> &CompoundSelector {
        self.tail.last().map_or(&self.head, |(_, c)| c)
    }

    /// 收集本选择器中所有 `.class` 名。
    pub fn collect_class_hooks(&self, out: &mut Vec<String>) {
        let mut seen: HashSet<String> = out.iter().cloned().collect();
        self.collect_class_hooks_into(out, &mut seen);
    }
}

/// 选择器组合符。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Combinator {
    /// 后代组合符（空白）。
    Descendant,
    /// 直接子元素组合符（`>`）。
    Child,
    /// 相邻后序兄弟组合符（`+`）。
    NextSibling,
    /// 通用后序兄弟组合符（`~`）。
    SubsequentSibling,
}

/// 单个元素上不带组合符的复合选择器。
pub struct CompoundSelector {
    /// 元素类型或通配符 `*`。
    pub element: Option<ElementSelector>,
    /// 其余简单选择器（类、ID、属性、伪类）。
    pub simples: Vec<SimpleSelector>,
    /// 可选尾随伪元素。
    pub pseudo_element: Option<PseudoElement>,
}

impl CompoundSelector {
    /// 收集复合选择器及其逻辑伪类参数中的 `.class` 名。
    pub fn collect_class_hooks(&self, out: &mut Vec<String>) {
        let mut seen: HashSet<String> = out.iter().cloned().collect();
        self.collect_class_hooks_into(out, &mut seen);
    }
}

/// 元素类型选择器。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ElementSelector {
    /// 通配符 `*`（特异性 0）。
    Universal,
    /// 元素标签名（特异性 `(0, 0, 1)`）。
    Tag(String),
    /// 任意命名空间通配符 `*|*`（特异性 0，匹配全部元素）。
    AnyNamespaceUniversal,
    /// 任意命名空间元素标签 `*|tag`（特异性 `(0, 0, 1)`，按标签名匹配）。
    AnyNamespaceTag(String),
    /// 空命名空间通配符 `|*`（特异性 0，永不匹配 HTML 元素）。
    NoNamespaceUniversal,
    /// 空命名空间元素标签 `|tag`（特异性 `(0, 0, 1)`，永不匹配 HTML 元素）。
    NoNamespaceTag(String),
}

/// 复合选择器内的简单选择器。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SimpleSelector {
    /// CSS Nesting 占位符 `&`（仅在 [`SelectorProfile::FullCascade`] 中解析，展开嵌套规则时替换）。
    Nesting,
    /// 类选择器 `.name`。
    Class(String),
    /// ID 选择器 `#name`。
    Id(String),
    /// 属性选择器 `[name]` 或 `[name op value]`。
    Attribute(AttributeSelector),
    /// 伪类 `:hover`、`:not(…)` 等。
    PseudoClass(PseudoClass),
}

impl SimpleSelector {
    /// 简单选择器的特异性。
    pub fn specificity(&self) -> Specificity {
        match self {
            Self::Nesting => Specificity::ZERO,
            Self::Id(_) => Specificity::ID,
            Self::Class(_) | Self::Attribute(_) => Specificity::CLASS,
            Self::PseudoClass(pseudo) => pseudo.specificity(),
        }
    }
}

/// 属性值匹配的大小写敏感度标志（CSS Selectors Level 4）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AttrCaseSensitivity {
    /// 未显式声明标志，由宿主语言属性语义决定默认行为。
    #[default]
    Default,
    /// 显式 `i` 标志：ASCII 大小写不敏感匹配。
    Insensitive,
    /// 显式 `s` 标志：严格大小写敏感匹配。
    Sensitive,
}

/// 属性选择器的命名空间前缀（CSS Selectors Level 4）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AttrNamespace {
    /// 未写前缀 `[attr]`（匹配无命名空间属性，包含全部 HTML 属性）。
    #[default]
    Default,
    /// 任意命名空间前缀 `[*|attr]`（匹配任意命名空间与无命名空间属性）。
    Any,
    /// 显式空命名空间前缀 `[|attr]`（匹配无命名空间属性，包含全部 HTML 属性）。
    None,
}

/// 属性选择器。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AttributeSelector {
    /// 命名空间前缀（默认、`*|` 或 `|`）。
    pub namespace: AttrNamespace,
    /// 属性名。
    pub name: String,
    /// 可选值匹配器；`None` 表示仅检查属性存在。
    pub matcher: Option<AttrMatcher>,
    /// 大小写敏感度标志（默认、`i` 或 `s`）。
    pub case_sensitivity: AttrCaseSensitivity,
}

/// 属性值匹配运算符。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AttrMatcher {
    /// `=` 精确相等。
    Exact(String),
    /// `~=` 空白分隔词包含。
    Includes(String),
    /// `^=` 前缀匹配。
    Prefix(String),
    /// `$=` 后缀匹配。
    Suffix(String),
    /// `*=` 子串匹配。
    Substring(String),
    /// `|=` 连字符前缀匹配（精确等于或紧接 `-`）。
    DashMatch(String),
}

/// 书写方向（供 `:dir(...)`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextDirection {
    /// 从左到右。
    Ltr,
    /// 从右到左。
    Rtl,
    /// CSS Selectors 4 在 `FullCascade` 下合法但永不匹配已知书写方向的其它 `<ident>`（如 `:dir(up)`）。
    Other,
}

/// `:nth-*(An+B)` 的线性位置公式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnPlusB {
    /// 步长 `A`。
    pub a: i32,
    /// 偏移 `B`。
    pub b: i32,
}

impl AnPlusB {
    /// 判断 1-based 序号 `index` 是否命中 `An + B`（要求 `n >= 0`）。
    pub const fn matches(self, index: usize) -> bool {
        if index == 0 || index > i32::MAX as usize {
            return false;
        }
        let idx = index as i64;
        let a = self.a as i64;
        let b = self.b as i64;
        if a == 0 {
            return idx == b;
        }
        let diff = idx - b;
        if diff % a != 0 {
            return false;
        }
        diff / a >= 0
    }
}

/// `:has(...)` 内的相对选择器。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RelativeSelector {
    /// 前导组合符（`None` 表示默认后代关系）。
    pub leading: Option<Combinator>,
    /// 相对目标选择器。
    pub selector: ComplexSelector,
}

/// 伪类。
pub enum PseudoClass {
    /// `:hover`
    Hover,
    /// `:focus`
    Focus,
    /// `:focus-visible`
    FocusVisible,
    /// `:focus-within`
    FocusWithin,
    /// `:active`
    Active,
    /// `:disabled`
    Disabled,
    /// `:enabled`
    Enabled,
    /// `:checked`
    Checked,
    /// `:indeterminate`
    Indeterminate,
    /// `:placeholder-shown`
    PlaceholderShown,
    /// `:autofill`
    Autofill,
    /// `:optional`
    Optional,
    /// `:required`
    Required,
    /// `:valid`
    Valid,
    /// `:invalid`
    Invalid,
    /// `:user-valid`
    UserValid,
    /// `:user-invalid`
    UserInvalid,
    /// `:in-range`
    InRange,
    /// `:out-of-range`
    OutOfRange,
    /// `:read-only`
    ReadOnly,
    /// `:read-write`
    ReadWrite,
    /// `:empty`
    Empty,
    /// `:target`
    Target,
    /// `:any-link`
    AnyLink,
    /// `:link`
    Link,
    /// `:visited`
    Visited,
    /// `:inert`
    Inert,
    /// `:open`
    Open,
    /// `:popover-open`（仅在 [`SelectorProfile::FullCascade`] 中接受，用于 Tailwind `open:` 语料）
    PopoverOpen,
    /// `:defined`（仅在 [`SelectorProfile::FullCascade`] 中接受）
    Defined,
    /// `:modal`（仅在 [`SelectorProfile::FullCascade`] 中接受）
    Modal,
    /// `:fullscreen`（仅在 [`SelectorProfile::FullCascade`] 中接受）
    Fullscreen,
    /// 浏览器供应商前缀或媒体/轨道运行时伪类（仅在 [`SelectorProfile::FullCascade`] 中接受）
    Vendor(String),
    /// `:default`
    Default,
    /// `:scope`
    Scope,
    /// `:root`
    Root,
    /// `:host`
    Host,
    /// `:first-child`
    FirstChild,
    /// `:last-child`
    LastChild,
    /// `:only-child`
    OnlyChild,
    /// `:first-of-type`
    FirstOfType,
    /// `:last-of-type`
    LastOfType,
    /// `:only-of-type`
    OnlyOfType,
    /// `:nth-child(An+B)`
    NthChild(AnPlusB),
    /// `:nth-child(An+B of S)`（CSS Selectors 4，仅 [`SelectorProfile::FullCascade`] 允许）。
    NthChildOf(AnPlusB, Vec<ComplexSelector>),
    /// `:nth-last-child(An+B)`
    NthLastChild(AnPlusB),
    /// `:nth-last-child(An+B of S)`（CSS Selectors 4，仅 [`SelectorProfile::FullCascade`] 允许）。
    NthLastChildOf(AnPlusB, Vec<ComplexSelector>),
    /// `:nth-of-type(An+B)`
    NthOfType(AnPlusB),
    /// `:nth-last-of-type(An+B)`
    NthLastOfType(AnPlusB),
    /// `:dir(ltr | rtl)`
    Dir(TextDirection),
    /// `:lang(<range>#)`（CSS Selectors 4，仅 [`SelectorProfile::FullCascade`] 允许）。
    Lang(Vec<String>),
    /// `:not(...)`：特异性取参数中最具体者。
    Not(Vec<ComplexSelector>),
    /// `:is(...)`：特异性取参数中最具体者。
    Is(Vec<ComplexSelector>),
    /// `:where(...)`：特异性恒为 0。
    Where(Vec<ComplexSelector>),
    /// `:has(...)`：特异性取参数中最具体者。
    Has(Vec<RelativeSelector>),
    /// `:host(<compound-selector>)`（CSS Scoping 1，仅 [`SelectorProfile::FullCascade`] 允许）。
    HostSelector(Box<CompoundSelector>),
    /// `:host-context(<compound-selector>)`（CSS Scoping 1，仅 [`SelectorProfile::FullCascade`] 允许）。
    HostContext(Box<CompoundSelector>),
}

/// 伪元素。
pub enum PseudoElement {
    /// `::before`
    Before,
    /// `::after`
    After,
    /// `::placeholder`
    Placeholder,
    /// `::selection`
    Selection,
    /// 仅在 [`SelectorProfile::FullCascade`] 中接受的其它标准伪元素（如 `::marker`、`::part(...)`）。
    Other(String),
    /// `::slotted(<compound-selector>)`（CSS Scoping 1，仅 [`SelectorProfile::FullCascade`] 允许）。
    Slotted(Box<CompoundSelector>),
    /// 级联伪元素链（如 `::part(x)::before`、`::slotted(.a)::before`、`::before::marker`）。
    Chained(Box<PseudoElement>, Box<PseudoElement>),
}

/// ZenUI 生产作者面允许的九种元素种类。
pub const ZENUI_ELEMENTS: &[&str] = &[
    "view",
    "text",
    "button",
    "checkbox",
    "text-input",
    "icon",
    "image",
    "overlay",
    "form",
];

/// 函数式伪类（`:not`/`:is`/`:where`/`:has`）允许的最大递归嵌套深度。
pub const MAX_SELECTOR_DEPTH: usize = 32;

/// 单个复杂选择器允许的最大组合符段数，防止深层回溯或栈消耗。
pub const MAX_COMBINATOR_CHAIN: usize = 64;

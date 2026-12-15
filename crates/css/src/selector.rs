//! 受限 CSS 选择器 AST、解析器与特异性计算。
//!
//! 生产作者面使用 [`SelectorProfile::Restricted`]，只接受 ZenUI 支持的元素种类、
//! 伪类、伪元素与有界 `:has()` / `:not()` / `:is()` / `:where()`，集合之外的写法在
//! 解析期拒绝并给替代建议。语料核对使用 [`SelectorProfile::FullCascade`]，额外接受
//! HTML 元素标签、通用相对选择器与 Tailwind 语料出现的标准伪元素，以便逐条比对特异性。

use std::collections::HashSet;
use std::ops::Add;

use crate::lexer::{
    CssToken, DelimKind, ParseError, SpannedToken, step_delim, tokenize, tokenize_tolerant_checked,
};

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

/// 属性选择器。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AttributeSelector {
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

/// 解析逗号分隔的选择器列表。
///
/// # Errors
///
/// 语法非法、嵌套超限或命中当前 [`SelectorProfile`] 拒绝的选择器形式时返回 [`ParseError`]。
pub fn parse_selector_list(
    input: &str,
    profile: SelectorProfile,
) -> Result<SelectorList, ParseError> {
    let tokens = if profile == SelectorProfile::FullCascade {
        let (toks, eof_unclosed) = tokenize_tolerant_checked(input);
        if eof_unclosed {
            return Err(ParseError::new("unterminated CSS token in selector", 0));
        }
        toks
    } else {
        tokenize(input)?
    };
    parse_selector_list_tokens(&tokens, profile)
}

/// 从已切分的记号流解析逗号分隔的选择器列表（供 `FullCascade` 样式表复用容错词法流）。
///
/// # Errors
///
/// 语法非法、嵌套超限或命中当前 [`SelectorProfile`] 拒绝的选择器形式时返回 [`ParseError`]。
pub fn parse_selector_list_tokens(
    tokens: &[SpannedToken],
    profile: SelectorProfile,
) -> Result<SelectorList, ParseError> {
    let mut parser = SelectorParser::new(tokens, profile, false, 0);
    let list = parser.parse_list()?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    Ok(list)
}

/// 解析选择器列表，且 `:is()`/`:where()` 按非容错规则严格校验。
///
/// 供 `CapabilityProfile::Current` 与 `@supports selector(...)` 等需要拒绝非法分支的场景使用。
///
/// # Errors
///
/// 语法非法、`:is()`/`:where()` 为空或含非法分支时返回 [`ParseError`]。
pub fn parse_selector_list_unforgiving(
    input: &str,
    profile: SelectorProfile,
) -> Result<SelectorList, ParseError> {
    let tokens = tokenize(input)?;
    let mut parser = SelectorParser::new_with_forgiving(&tokens, profile, false, 0, false);
    let list = parser.parse_list()?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    Ok(list)
}

/// 解析单个复杂选择器（不允许顶层逗号），且 `:is()`/`:where()` 按非容错规则严格校验。
///
/// 供 `@supports selector(...)` 等需要按 CSS Conditional Rules 4 非容错语义判定支持度的调用方使用。
///
/// # Errors
///
/// 语法非法、包含多个逗号分支、`:is()`/`:where()` 为空或含非法分支时返回 [`ParseError`]。
pub fn parse_complex_selector_unforgiving(
    input: &str,
    profile: SelectorProfile,
) -> Result<ComplexSelector, ParseError> {
    let tokens = tokenize(input)?;
    let mut parser = SelectorParser::new_strict_supports(&tokens, profile);
    let list = parser.parse_list()?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    if list.selectors.len() != 1 {
        return Err(ParseError::new("expected a single selector without `,`", 0));
    }
    Ok(list.selectors.into_iter().next().expect("checked length 1"))
}

/// 解析单个复杂选择器（不允许顶层逗号）。
///
/// # Errors
///
/// 语法非法、包含多个逗号分支或命中当前 [`SelectorProfile`] 拒绝形式时返回 [`ParseError`]。
pub fn parse_complex_selector(
    input: &str,
    profile: SelectorProfile,
) -> Result<ComplexSelector, ParseError> {
    let list = parse_selector_list(input, profile)?;
    if list.selectors.len() != 1 {
        return Err(ParseError::new("expected a single selector without `,`", 0));
    }
    Ok(list.selectors.into_iter().next().expect("checked length 1"))
}

/// 在 `FullCascade` 下解析 CSS Nesting Level 1 相对选择器列表（供测试直接调用）。
#[cfg(test)]
pub(crate) fn parse_nested_selector_list(input: &str) -> Result<Vec<RelativeSelector>, ParseError> {
    let (tokens, eof_unclosed) = tokenize_tolerant_checked(input);
    if eof_unclosed {
        return Err(ParseError::new("unterminated CSS token in selector", 0));
    }
    parse_nested_selector_list_tokens(&tokens)
}

/// 在 `FullCascade` 下从容错词法流解析 CSS Nesting Level 1 相对选择器列表（允许前导 `>` / `+` / `~` 及伪元素）。
pub(crate) fn parse_nested_selector_list_tokens(
    tokens: &[SpannedToken],
) -> Result<Vec<RelativeSelector>, ParseError> {
    let mut parser = SelectorParser::new(tokens, SelectorProfile::FullCascade, false, 0);
    let mut out = Vec::new();
    loop {
        parser.skip_ws();
        let leading = parser.parse_combinator_delim();
        let selector = parser.parse_complex()?;
        out.push(RelativeSelector { leading, selector });
        parser.skip_ws();
        if matches!(
            parser.peek(),
            Some(SpannedToken {
                token: CssToken::Comma,
                ..
            })
        ) {
            parser.pos += 1;
        } else {
            break;
        }
    }
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    Ok(out)
}

struct SelectorParser<'a> {
    tokens: &'a [SpannedToken],
    pos: usize,
    profile: SelectorProfile,
    disallow_has: bool,
    compound_only: bool,
    depth: usize,
    forgiving: bool,
    strict_known_pseudos: bool,
    trailing_policy: Option<TrailingPseudoPolicy>,
}

impl<'a> SelectorParser<'a> {
    fn new(
        tokens: &'a [SpannedToken],
        profile: SelectorProfile,
        disallow_has: bool,
        depth: usize,
    ) -> Self {
        Self::new_with_forgiving(
            tokens,
            profile,
            disallow_has,
            depth,
            profile == SelectorProfile::FullCascade,
        )
    }

    fn new_with_forgiving(
        tokens: &'a [SpannedToken],
        profile: SelectorProfile,
        disallow_has: bool,
        depth: usize,
        forgiving: bool,
    ) -> Self {
        Self::new_full(tokens, profile, disallow_has, depth, forgiving, false)
    }

    fn new_strict_supports(tokens: &'a [SpannedToken], profile: SelectorProfile) -> Self {
        Self::new_full(tokens, profile, false, 0, false, true)
    }

    fn new_full(
        tokens: &'a [SpannedToken],
        profile: SelectorProfile,
        disallow_has: bool,
        depth: usize,
        forgiving: bool,
        strict_known_pseudos: bool,
    ) -> Self {
        Self {
            tokens,
            pos: 0,
            profile,
            disallow_has,
            compound_only: false,
            depth,
            forgiving,
            strict_known_pseudos,
            trailing_policy: None,
        }
    }

    fn child_parser(
        &self,
        tokens: &'a [SpannedToken],
        disallow_has: bool,
        compound_only: bool,
        inherit_trailing_policy: bool,
    ) -> Self {
        Self {
            tokens,
            pos: 0,
            profile: self.profile,
            disallow_has,
            compound_only,
            depth: self.depth + 1,
            forgiving: self.forgiving,
            strict_known_pseudos: self.strict_known_pseudos,
            trailing_policy: if inherit_trailing_policy {
                self.trailing_policy
            } else {
                None
            },
        }
    }

    fn peek(&self) -> Option<&'a SpannedToken> {
        self.tokens.get(self.pos)
    }

    fn current_offset(&self) -> usize {
        self.peek()
            .map(|t| t.span.offset)
            .or_else(|| self.tokens.last().map(|t| t.span.offset + t.span.len))
            .unwrap_or(0)
    }

    fn bump(&mut self) -> Option<&'a SpannedToken> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn skip_ws(&mut self) -> bool {
        let mut skipped = false;
        while matches!(
            self.peek(),
            Some(SpannedToken {
                token: CssToken::Whitespace,
                ..
            })
        ) {
            self.pos += 1;
            skipped = true;
        }
        skipped
    }

    fn parse_list(&mut self) -> Result<SelectorList, ParseError> {
        let mut selectors = Vec::new();
        loop {
            self.skip_ws();
            selectors.push(self.parse_complex()?);
            self.skip_ws();
            if matches!(
                self.peek(),
                Some(SpannedToken {
                    token: CssToken::Comma,
                    ..
                })
            ) {
                self.pos += 1;
            } else {
                break;
            }
        }
        Ok(SelectorList { selectors })
    }

    fn parse_combinator_delim(&mut self) -> Option<Combinator> {
        let comb = match self.peek().map(|t| &t.token) {
            Some(CssToken::Delim('>')) => Combinator::Child,
            Some(CssToken::Delim('+')) => Combinator::NextSibling,
            Some(CssToken::Delim('~')) => Combinator::SubsequentSibling,
            _ => return None,
        };
        self.pos += 1;
        self.skip_ws();
        Some(comb)
    }

    fn parse_complex(&mut self) -> Result<ComplexSelector, ParseError> {
        self.skip_ws();
        let head = self.parse_compound()?;
        let mut tail = Vec::new();
        loop {
            let had_ws = self.skip_ws();
            let combinator = if let Some(comb) = self.parse_combinator_delim() {
                Some(comb)
            } else {
                match self.peek().map(|t| &t.token) {
                    Some(CssToken::Comma | CssToken::RightParen) | None => None,
                    Some(_) if had_ws => Some(Combinator::Descendant),
                    Some(other) => {
                        return Err(ParseError::new(
                            format!("unexpected token `{other:?}` in selector"),
                            self.current_offset(),
                        ));
                    }
                }
            };
            let Some(combinator) = combinator else {
                break;
            };
            let prev_has_pseudo_element = tail.last().map_or(
                head.pseudo_element.is_some(),
                |(_, c): &(Combinator, CompoundSelector)| c.pseudo_element.is_some(),
            );
            if prev_has_pseudo_element {
                return Err(ParseError::new(
                    "pseudo-element cannot appear before a selector combinator",
                    self.current_offset(),
                ));
            }
            if tail.len() >= MAX_COMBINATOR_CHAIN {
                return Err(ParseError::new(
                    "selector combinator chain exceeds maximum length",
                    self.current_offset(),
                ));
            }
            let next = self.parse_compound()?;
            tail.push((combinator, next));
        }
        Ok(ComplexSelector { head, tail })
    }

    fn parse_compound(&mut self) -> Result<CompoundSelector, ParseError> {
        let start = self.current_offset();
        let mut element = None;
        let mut simples = Vec::new();
        let mut pseudo_element = None;
        let mut pseudo_chain_depth = 0usize;

        // 可选前导元素类型或 `*`（不能出现在 `&` 或其他简单选择器之后）。
        if let Some(tok) = self.peek() {
            match &tok.token {
                CssToken::Delim('*') => {
                    self.pos += 1;
                    element = Some(ElementSelector::Universal);
                }
                CssToken::Ident(tag) => {
                    let lower = tag.to_ascii_lowercase();
                    if self.profile == SelectorProfile::Restricted
                        && !ZENUI_ELEMENTS.contains(&lower.as_str())
                    {
                        return Err(ParseError::new(
                            format!("unsupported element selector `{tag}`"),
                            tok.span.offset,
                        )
                        .with_suggestion(
                            "use a ZenUI intrinsic (`view`, `text`, `button`, `checkbox`, \
                             `text-input`, `icon`, `image`, `overlay`, `form`) or a class/data selector",
                        ));
                    }
                    self.pos += 1;
                    element = Some(ElementSelector::Tag(lower));
                }
                _ => {}
            }
        }

        while let Some(tok) = self.peek() {
            match &tok.token {
                CssToken::Delim('&') if self.profile == SelectorProfile::FullCascade => {
                    if pseudo_element.is_some() {
                        return Err(ParseError::new(
                            "nesting selector `&` cannot follow a pseudo-element",
                            tok.span.offset,
                        ));
                    }
                    self.pos += 1;
                    simples.push(SimpleSelector::Nesting);
                }
                CssToken::Delim('.') => {
                    if pseudo_element.is_some() {
                        return Err(ParseError::new(
                            "class selector cannot follow a pseudo-element",
                            tok.span.offset,
                        ));
                    }
                    self.pos += 1;
                    let Some(SpannedToken {
                        token: CssToken::Ident(name),
                        ..
                    }) = self.bump()
                    else {
                        return Err(ParseError::new(
                            "expected class name after `.`",
                            self.current_offset(),
                        ));
                    };
                    simples.push(SimpleSelector::Class(name.clone()));
                }
                CssToken::Hash { value, is_id } => {
                    if pseudo_element.is_some() {
                        return Err(ParseError::new(
                            "id selector cannot follow a pseudo-element",
                            tok.span.offset,
                        ));
                    }
                    if !*is_id {
                        return Err(ParseError::new(
                            format!("invalid id selector `#{value}`"),
                            tok.span.offset,
                        ));
                    }
                    self.pos += 1;
                    simples.push(SimpleSelector::Id(value.clone()));
                }
                CssToken::LeftBracket => {
                    if pseudo_element.is_some() {
                        return Err(ParseError::new(
                            "attribute selector cannot follow a pseudo-element",
                            tok.span.offset,
                        ));
                    }
                    simples.push(SimpleSelector::Attribute(self.parse_attribute()?));
                }
                CssToken::Colon => {
                    self.pos += 1;
                    if matches!(
                        self.peek(),
                        Some(SpannedToken {
                            token: CssToken::Colon,
                            ..
                        })
                    ) {
                        self.pos += 1;
                        let next_pe = self.parse_pseudo_element()?;
                        attach_pseudo_element(
                            &mut pseudo_element,
                            &mut pseudo_chain_depth,
                            next_pe,
                            self.profile,
                            tok.span.offset,
                        )?;
                    } else if self.profile == SelectorProfile::FullCascade
                        && let Some(SpannedToken {
                            token: CssToken::Ident(name),
                            ..
                        }) = self.peek()
                        && let Some(next_pe) = parse_legacy_single_colon_pseudo_element(name)
                    {
                        self.pos += 1;
                        attach_pseudo_element(
                            &mut pseudo_element,
                            &mut pseudo_chain_depth,
                            next_pe,
                            self.profile,
                            tok.span.offset,
                        )?;
                    } else if let Some(ref pe) = pseudo_element {
                        let policy = if self.profile == SelectorProfile::FullCascade {
                            trailing_policy_for_pseudo_element(pe)
                        } else {
                            TrailingPseudoPolicy::None
                        };
                        if policy == TrailingPseudoPolicy::None {
                            return Err(ParseError::new(
                                "pseudo-class cannot follow a pseudo-element",
                                tok.span.offset,
                            ));
                        }
                        let prev_policy = self.trailing_policy.replace(policy);
                        let pc_res = self.parse_pseudo_class();
                        self.trailing_policy = prev_policy;
                        let pc = pc_res?;
                        if is_pseudo_allowed_after(&pc, policy) {
                            simples.push(SimpleSelector::PseudoClass(pc));
                        } else {
                            return Err(ParseError::new(
                                "pseudo-class cannot follow this pseudo-element",
                                tok.span.offset,
                            ));
                        }
                    } else {
                        simples.push(SimpleSelector::PseudoClass(self.parse_pseudo_class()?));
                    }
                }
                _ => break,
            }
        }

        if element.is_none() && simples.is_empty() && pseudo_element.is_none() {
            return Err(ParseError::new("expected a selector", start));
        }

        Ok(CompoundSelector {
            element,
            simples,
            pseudo_element,
        })
    }

    fn parse_attribute(&mut self) -> Result<AttributeSelector, ParseError> {
        let start = self.current_offset();
        self.pos += 1; // `[`
        self.skip_ws();
        let Some(SpannedToken {
            token: CssToken::Ident(name),
            ..
        }) = self.bump()
        else {
            return Err(ParseError::new(
                "expected attribute name after `[`",
                self.current_offset(),
            ));
        };
        let name = name.clone();
        self.skip_ws();
        if matches!(
            self.peek(),
            Some(SpannedToken {
                token: CssToken::RightBracket,
                ..
            })
        ) {
            self.pos += 1;
            return Ok(AttributeSelector {
                name,
                matcher: None,
                case_sensitivity: AttrCaseSensitivity::Default,
            });
        }
        let op_offset = self.current_offset();
        let op = match self.bump().map(|t| &t.token) {
            Some(CssToken::Delim('=')) => "=",
            Some(CssToken::Delim(c @ ('~' | '^' | '$' | '*'))) => {
                if !matches!(self.bump().map(|t| &t.token), Some(CssToken::Delim('='))) {
                    return Err(ParseError::new(
                        format!("expected `=` after `{c}` in attribute selector"),
                        op_offset,
                    ));
                }
                match c {
                    '~' => "~=",
                    '^' => "^=",
                    '$' => "$=",
                    '*' => "*=",
                    _ => unreachable!(),
                }
            }
            Some(CssToken::Delim('|')) => {
                if self.profile == SelectorProfile::Restricted {
                    return Err(ParseError::new(
                        "attribute matcher `|=` is not supported",
                        op_offset,
                    )
                    .with_suggestion("use exact `=` or prefix `^=` matching"));
                }
                if !matches!(self.bump().map(|t| &t.token), Some(CssToken::Delim('='))) {
                    return Err(ParseError::new(
                        "expected `=` after `|` in attribute selector",
                        op_offset,
                    ));
                }
                "|="
            }
            _ => {
                return Err(ParseError::new(
                    "expected attribute matcher (`=`, `~=`, `^=`, `$=`, `*=`) or `]`",
                    op_offset,
                ));
            }
        };
        self.skip_ws();
        let val = match self.bump().map(|t| &t.token) {
            Some(CssToken::String(s) | CssToken::Ident(s)) => s.clone(),
            _ => {
                return Err(ParseError::new(
                    "expected attribute value string or identifier",
                    self.current_offset(),
                ));
            }
        };
        self.skip_ws();
        let mut case_sensitivity = AttrCaseSensitivity::Default;
        if let Some(SpannedToken {
            token: CssToken::Ident(flag),
            span,
        }) = self.peek()
        {
            if flag.eq_ignore_ascii_case("i") {
                case_sensitivity = AttrCaseSensitivity::Insensitive;
                self.pos += 1;
            } else if flag.eq_ignore_ascii_case("s") {
                case_sensitivity = AttrCaseSensitivity::Sensitive;
                self.pos += 1;
            } else {
                return Err(ParseError::new(
                    format!("unknown attribute selector flag `{flag}`"),
                    span.offset,
                ));
            }
            self.skip_ws();
        }
        if !matches!(self.bump().map(|t| &t.token), Some(CssToken::RightBracket)) {
            return Err(ParseError::new(
                "unterminated attribute selector: expected `]`",
                start,
            ));
        }
        let matcher = Some(match op {
            "=" => AttrMatcher::Exact(val),
            "~=" => AttrMatcher::Includes(val),
            "^=" => AttrMatcher::Prefix(val),
            "$=" => AttrMatcher::Suffix(val),
            "*=" => AttrMatcher::Substring(val),
            "|=" => AttrMatcher::DashMatch(val),
            _ => unreachable!(),
        });
        Ok(AttributeSelector {
            name,
            matcher,
            case_sensitivity,
        })
    }

    fn parse_pseudo_element(&mut self) -> Result<PseudoElement, ParseError> {
        let offset = self.current_offset();
        match self.bump() {
            Some(SpannedToken {
                token: CssToken::Ident(name),
                ..
            }) => parse_ident_pseudo_element(name, offset, self.profile, self.strict_known_pseudos),
            Some(SpannedToken {
                token: CssToken::Function(name),
                ..
            }) if self.profile == SelectorProfile::FullCascade => {
                let lower = name.to_ascii_lowercase();
                let inner = self.take_balanced_parens(offset)?;
                if lower == "slotted" {
                    if self.depth >= MAX_SELECTOR_DEPTH {
                        return Err(ParseError::new(
                            "selector nesting exceeds maximum depth",
                            offset,
                        ));
                    }
                    let mut sub = self.child_parser(inner, true, true, false);
                    sub.skip_ws();
                    let compound = sub.parse_compound()?;
                    sub.skip_ws();
                    if compound.pseudo_element.is_some() || sub.peek().is_some() {
                        return Err(ParseError::new(
                            "`::slotted(...)` requires a single compound selector without pseudo-elements",
                            offset,
                        ));
                    }
                    return Ok(PseudoElement::Slotted(Box::new(compound)));
                }
                if lower == "cue" {
                    if self.depth >= MAX_SELECTOR_DEPTH {
                        return Err(ParseError::new(
                            "selector nesting exceeds maximum depth",
                            offset,
                        ));
                    }
                    let branches = split_top_level_commas(inner);
                    if branches.is_empty() {
                        return Err(ParseError::new("empty `::cue(...)` selector list", offset));
                    }
                    for branch in branches {
                        let mut sub = self.child_parser(branch, true, true, false);
                        sub.skip_ws();
                        let compound = sub.parse_compound()?;
                        sub.skip_ws();
                        if compound.pseudo_element.is_some() || sub.peek().is_some() {
                            return Err(ParseError::new(
                                "`::cue(...)` requires compound selectors without pseudo-elements",
                                offset,
                            ));
                        }
                    }
                    return Ok(PseudoElement::Other("cue(...)".to_owned()));
                }
                if is_valid_functional_pseudo_element_args(&lower, inner) {
                    return Ok(PseudoElement::Other(format!("{lower}(...)")));
                }
                Err(ParseError::new(
                    format!("unsupported or invalid functional pseudo-element `::{lower}(…)`"),
                    offset,
                ))
            }
            _ => Err(ParseError::new(
                "expected pseudo-element name after `::`",
                offset,
            )),
        }
    }

    fn parse_pseudo_class(&mut self) -> Result<PseudoClass, ParseError> {
        let offset = self.current_offset();
        match self.bump() {
            Some(SpannedToken {
                token: CssToken::Ident(name),
                ..
            }) => parse_ident_pseudo_class(name, offset, self.profile, self.strict_known_pseudos),
            Some(SpannedToken {
                token: CssToken::Function(name),
                ..
            }) => {
                let lower = name.to_ascii_lowercase();
                let inner = self.take_balanced_parens(offset)?;
                match lower.as_str() {
                    "not" | "is" | "where" => {
                        if self.depth >= MAX_SELECTOR_DEPTH {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                offset,
                            ));
                        }
                        if self.forgiving && matches!(lower.as_str(), "is" | "where") {
                            let mut surviving = Vec::new();
                            for branch in split_top_level_commas(inner) {
                                if branch
                                    .iter()
                                    .all(|t| matches!(t.token, CssToken::Whitespace))
                                {
                                    continue;
                                }
                                let mut sub = self.child_parser(
                                    branch,
                                    self.disallow_has,
                                    self.compound_only,
                                    true,
                                );
                                match sub.parse_complex() {
                                    Ok(sel) => {
                                        sub.skip_ws();
                                        let policy_ok = self.trailing_policy.is_none_or(|p| {
                                            is_complex_allowed_after_pseudo(&sel, p)
                                        });
                                        if sub.peek().is_none()
                                            && !selector_contains_pseudo_element(&sel)
                                            && (!self.compound_only || sel.tail.is_empty())
                                            && policy_ok
                                        {
                                            surviving.push(sel);
                                        }
                                    }
                                    Err(err)
                                        if err.message().contains("maximum depth")
                                            || err.message().contains("combinator chain") =>
                                    {
                                        return Err(err);
                                    }
                                    Err(_) => {}
                                }
                            }
                            return Ok(if lower == "is" {
                                PseudoClass::Is(surviving)
                            } else {
                                PseudoClass::Where(surviving)
                            });
                        }
                        let mut sub =
                            self.child_parser(inner, self.disallow_has, self.compound_only, true);
                        let list = sub.parse_list()?;
                        sub.skip_ws();
                        if let Some(extra) = sub.peek() {
                            return Err(ParseError::new(
                                format!("unexpected token in `:{lower}(…)`"),
                                extra.span.offset,
                            ));
                        }
                        for sel in &list.selectors {
                            if selector_contains_pseudo_element(sel) {
                                return Err(ParseError::new(
                                    format!("pseudo-elements are not allowed inside `:{lower}(…)`"),
                                    offset,
                                ));
                            }
                            if (self.profile == SelectorProfile::Restricted || self.compound_only)
                                && !sel.tail.is_empty()
                            {
                                return Err(ParseError::new(
                                    format!("`:{lower}(…)` only accepts compound selectors"),
                                    offset,
                                )
                                .with_suggestion("move combinators outside `:{not,is,where}(…)`"));
                            }
                        }
                        Ok(match lower.as_str() {
                            "not" => PseudoClass::Not(list.selectors),
                            "is" => PseudoClass::Is(list.selectors),
                            "where" => PseudoClass::Where(list.selectors),
                            _ => unreachable!(),
                        })
                    }
                    "has" => {
                        if self.disallow_has {
                            return Err(ParseError::new(
                                "nested `:has()` selectors are not allowed",
                                offset,
                            ));
                        }
                        if self.depth >= MAX_SELECTOR_DEPTH {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                offset,
                            ));
                        }
                        let mut sub = self.child_parser(inner, true, false, false);
                        let rels = sub.parse_relative_list(offset)?;
                        Ok(PseudoClass::Has(rels))
                    }
                    "nth-child" | "nth-last-child" => {
                        let is_last = lower == "nth-last-child";
                        if let Some((ab_tokens, sel_tokens)) = split_nth_of_clause(inner) {
                            if self.profile != SelectorProfile::FullCascade {
                                return Err(ParseError::new(
                                    format!(
                                        "`:{lower}(… of …)` is outside the restricted selector profile"
                                    ),
                                    offset,
                                ));
                            }
                            if self.depth >= MAX_SELECTOR_DEPTH {
                                return Err(ParseError::new(
                                    "selector nesting exceeds maximum depth",
                                    offset,
                                ));
                            }
                            let ab = parse_an_plus_b(ab_tokens, offset)?;
                            // CSS Selectors 4: `of <complex-selector-list>` 顶层非容错（`parse_list()` 严格），
                            // 同时透传 `self.forgiving` 以保留内层 `:is()` / `:where()` 在样式表中的容错语义。
                            let mut sub = self.child_parser(
                                sel_tokens,
                                self.disallow_has,
                                self.compound_only,
                                false,
                            );
                            let list = sub.parse_list()?;
                            sub.skip_ws();
                            if let Some(extra) = sub.peek() {
                                return Err(ParseError::new(
                                    format!("unexpected token in `:{lower}(… of …)`"),
                                    extra.span.offset,
                                ));
                            }
                            if list.selectors.is_empty() {
                                return Err(ParseError::new(
                                    format!("empty selector list after `of` in `:{lower}(…)`"),
                                    offset,
                                ));
                            }
                            for sel in &list.selectors {
                                if selector_contains_pseudo_element(sel) {
                                    return Err(ParseError::new(
                                        format!(
                                            "pseudo-elements are not allowed inside `:{lower}(… of …)`"
                                        ),
                                        offset,
                                    ));
                                }
                            }
                            Ok(if is_last {
                                PseudoClass::NthLastChildOf(ab, list.selectors)
                            } else {
                                PseudoClass::NthChildOf(ab, list.selectors)
                            })
                        } else {
                            let ab = parse_an_plus_b(inner, offset)?;
                            Ok(if is_last {
                                PseudoClass::NthLastChild(ab)
                            } else {
                                PseudoClass::NthChild(ab)
                            })
                        }
                    }
                    "nth-of-type" => Ok(PseudoClass::NthOfType(parse_an_plus_b(inner, offset)?)),
                    "nth-last-of-type" => {
                        Ok(PseudoClass::NthLastOfType(parse_an_plus_b(inner, offset)?))
                    }
                    "dir" => {
                        let dir =
                            parse_dir(inner, offset, self.profile == SelectorProfile::FullCascade)?;
                        Ok(PseudoClass::Dir(dir))
                    }
                    "lang" if self.profile == SelectorProfile::FullCascade => {
                        Ok(PseudoClass::Lang(parse_lang_pseudo_args(inner, offset)?))
                    }
                    "state" if self.profile == SelectorProfile::FullCascade => {
                        if !is_valid_state_pseudo_args(inner) {
                            return Err(ParseError::new(
                                "`:state(...)` requires a single custom-state identifier",
                                offset,
                            ));
                        }
                        Ok(PseudoClass::Vendor("state(...)".to_owned()))
                    }
                    "host" | "host-context" if self.profile == SelectorProfile::FullCascade => {
                        if self.depth >= MAX_SELECTOR_DEPTH {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                offset,
                            ));
                        }
                        let mut sub = self.child_parser(inner, true, true, false);
                        sub.skip_ws();
                        let compound = sub.parse_compound()?;
                        sub.skip_ws();
                        if compound.pseudo_element.is_some() || sub.peek().is_some() {
                            return Err(ParseError::new(
                                format!("`:{lower}(...)` requires a single compound selector"),
                                offset,
                            ));
                        }
                        Ok(if lower == "host" {
                            PseudoClass::HostSelector(Box::new(compound))
                        } else {
                            PseudoClass::HostContext(Box::new(compound))
                        })
                    }
                    other => Err(ParseError::new(
                        format!("unsupported functional pseudo-class `:{other}(…)`"),
                        offset,
                    )),
                }
            }
            _ => Err(ParseError::new(
                "expected pseudo-class name after `:`",
                offset,
            )),
        }
    }

    fn parse_relative_list(
        &mut self,
        has_offset: usize,
    ) -> Result<Vec<RelativeSelector>, ParseError> {
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            let comb_offset = self.current_offset();
            let leading = self.parse_combinator_delim();
            if leading == Some(Combinator::SubsequentSibling)
                && self.profile == SelectorProfile::Restricted
            {
                return Err(ParseError::new(
                    "`:has(~ …)` is outside the bounded `:has()` subset",
                    comb_offset,
                )
                .with_suggestion(
                    "use `:has(compound)`, `:has(> compound)`, or `:has(+ compound)`",
                ));
            }
            let selector = self.parse_complex()?;
            if selector_contains_pseudo_element(&selector) {
                return Err(ParseError::new(
                    "pseudo-elements are not allowed inside `:has(…)`",
                    has_offset,
                ));
            }
            if self.profile == SelectorProfile::Restricted && !selector.tail.is_empty() {
                return Err(ParseError::new(
                    "`:has(…)` only accepts a compound selector, `> compound`, or `+ compound`",
                    has_offset,
                )
                .with_suggestion("simplify the `:has()` argument to one compound selector"));
            }
            out.push(RelativeSelector { leading, selector });
            self.skip_ws();
            if matches!(
                self.peek(),
                Some(SpannedToken {
                    token: CssToken::Comma,
                    ..
                })
            ) {
                self.pos += 1;
            } else {
                break;
            }
        }
        if let Some(extra) = self.peek() {
            return Err(ParseError::new(
                "unexpected token inside `:has(…)`",
                extra.span.offset,
            ));
        }
        Ok(out)
    }

    fn take_balanced_parens(
        &mut self,
        open_offset: usize,
    ) -> Result<&'a [SpannedToken], ParseError> {
        let start = self.pos;
        let mut stack = vec![DelimKind::Paren];
        let max_delims = crate::value::MAX_VALUE_DEPTH;
        while let Some(tok) = self.peek() {
            if self.forgiving {
                // CSS Syntax Level 3 简单块消费：在容错解析模式下，函数体 `(...)` 内孤立的 `]`/`}`
                // 或嵌套 `[...]`/`{...}` 内错配的 `)` 不提前中断消费，留待内层容错/严格分支分别校验。
                match tok.token {
                    CssToken::LeftParen | CssToken::Function(_) => {
                        if stack.len() >= max_delims {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                tok.span.offset,
                            ));
                        }
                        stack.push(DelimKind::Paren);
                    }
                    CssToken::LeftBracket => {
                        if stack.len() >= max_delims {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                tok.span.offset,
                            ));
                        }
                        stack.push(DelimKind::Bracket);
                    }
                    CssToken::LeftBrace => {
                        if stack.len() >= max_delims {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                tok.span.offset,
                            ));
                        }
                        stack.push(DelimKind::Brace);
                    }
                    CssToken::RightParen if stack.last() == Some(&DelimKind::Paren) => {
                        stack.pop();
                    }
                    CssToken::RightBracket if stack.last() == Some(&DelimKind::Bracket) => {
                        stack.pop();
                    }
                    CssToken::RightBrace if stack.last() == Some(&DelimKind::Brace) => {
                        stack.pop();
                    }
                    _ => {}
                }
            } else {
                step_delim(&mut stack, &tok.token)
                    .map_err(|msg| ParseError::new(msg, tok.span.offset))?;
                if stack.len() > max_delims {
                    return Err(ParseError::new(
                        "selector nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
            }
            if stack.is_empty() {
                let slice = &self.tokens[start..self.pos];
                self.pos += 1;
                return Ok(slice);
            }
            self.pos += 1;
        }
        Err(ParseError::new(
            "unterminated `(` in pseudo-class",
            open_offset,
        ))
    }
}

use crate::selector_an_plus_b::{
    TrailingPseudoPolicy, attach_pseudo_element, is_complex_allowed_after_pseudo,
    is_pseudo_allowed_after, is_valid_functional_pseudo_element_args, is_valid_state_pseudo_args,
    parse_an_plus_b, parse_dir, parse_ident_pseudo_class, parse_ident_pseudo_element,
    parse_lang_pseudo_args, parse_legacy_single_colon_pseudo_element, split_nth_of_clause,
    split_top_level_commas, trailing_policy_for_pseudo_element,
};

pub(crate) fn selector_contains_pseudo_element(sel: &ComplexSelector) -> bool {
    sel.head.pseudo_element.is_some() || sel.tail.iter().any(|(_, c)| c.pseudo_element.is_some())
}

#[cfg(test)]
#[path = "selector_tests.rs"]
mod tests;

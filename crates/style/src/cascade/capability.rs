//! 声明式样式能力矩阵：统一定义当前渲染器准入边界、后续步骤项与永久拒绝项。
//!
//! 引擎核心本身使用完整 CSS 级联档位（[`CapabilityMatrix::FULL_CASCADE`]）以便对
//! Tailwind 4.3.5 与原始 CSS 语料做全量核对；生产作者面（`class`、`style="…"`、
//! `css!`）通过 [`CapabilityMatrix::CURRENT`] 在解析期统一把关：
//! 当前渲染器尚不能绘制/布局的属性、值、简写分量、伪类或伪元素都在这里返回结构化的
//! [`CapabilityError`]（含步骤编号与替代建议），绝不在布局或绘制期 `unimplemented!()`。

use std::fmt;

use zenui_css::at_rule::{
    SupportsCondition, parse_container_query_list, parse_media_query_list,
    parse_media_query_list_full_cascade, parse_supports_condition,
};
use zenui_css::parser::{
    ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition, parse_inline_style,
    parse_inline_style_full_cascade, parse_stylesheet,
};
use zenui_css::selector::{
    Combinator, ComplexSelector, CompoundSelector, ElementSelector, PseudoClass, PseudoElement,
    SelectorList, SelectorProfile, SimpleSelector, ZENUI_ELEMENTS, parse_selector_list,
    parse_selector_list_unforgiving,
};
use zenui_css::value::CssValue;

use super::capability_conditions::{check_property_rule, check_rule_condition};
use super::capability_values::check_property_value;
use super::property::{PropertyId, StandardProperty};

/// 单项能力在某档位下的准入状态。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CapabilityStatus {
    /// 当前档位已支持并可进入布局或绘制。
    Supported,
    /// 属于已规划的后续步骤，在当前阶段于解析期显式拒绝。
    Deferred {
        /// 预计落地阶段标签（如 `"S02"`..`"S09"`）。
        step: &'static str,
        /// 拒绝原因。
        reason: &'static str,
        /// 可选的当前阶段替代写法。
        suggestion: Option<&'static str>,
    },
    /// 超出 ZenUI 桌面渲染模型的永久不支持项。
    Unsupported {
        /// 拒绝原因。
        reason: &'static str,
        /// 给开发者的替代写法建议。
        suggestion: &'static str,
    },
}

impl CapabilityStatus {
    /// 是否允许通过准入。
    pub const fn is_supported(self) -> bool {
        matches!(self, Self::Supported)
    }
}

/// 能力矩阵拒绝一条声明、选择器或规则时返回的诊断。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityError {
    /// 被拒对象（如 `"display: inline-flex"`、`"backdrop-filter"`、`"::before"`）。
    pub target: String,
    /// 拒绝类别与说明。
    pub status: CapabilityStatus,
}

impl CapabilityError {
    /// 构造一条能力拒绝错误。
    pub fn new(target: impl Into<String>, status: CapabilityStatus) -> Self {
        Self {
            target: target.into(),
            status,
        }
    }

    /// 可选的替代写法建议。
    pub const fn suggestion(&self) -> Option<&'static str> {
        match self.status {
            CapabilityStatus::Supported => None,
            CapabilityStatus::Deferred { suggestion, .. } => suggestion,
            CapabilityStatus::Unsupported { suggestion, .. } => Some(suggestion),
        }
    }
}

impl fmt::Display for CapabilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            CapabilityStatus::Supported => write!(f, "`{}` is supported", self.target),
            CapabilityStatus::Deferred {
                step,
                reason,
                suggestion,
            } => {
                write!(
                    f,
                    "`{}` is not yet supported in this step (planned for {step}): {reason}",
                    self.target
                )?;
                if let Some(hint) = suggestion {
                    write!(f, " (hint: {hint})")?;
                }
                Ok(())
            }
            CapabilityStatus::Unsupported { reason, suggestion } => {
                write!(
                    f,
                    "`{}` is not supported by ZenUI: {reason} (hint: {suggestion})",
                    self.target
                )
            }
        }
    }
}

impl std::error::Error for CapabilityError {}

/// 能力矩阵档位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CapabilityProfile {
    /// 生产作者面：匹配 S01 引擎核心（现有 `zenui-render` 绘制/布局原语 + S01 resolve
    /// 的固定 `1rem = 16pt` 与带尺寸条件的具名 `@container` 查询）的实际能力边界。
    Current,
    /// 完整 CSS 级联档位：放行语料核对所需的全部标准 CSS 属性、值与伪元素。
    FullCascade,
}

/// 声明式能力矩阵入口。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapabilityMatrix {
    profile: CapabilityProfile,
}

impl CapabilityMatrix {
    /// 当前阶段（S01）生产作者面的能力矩阵。
    pub const CURRENT: Self = Self {
        profile: CapabilityProfile::Current,
    };

    /// 完整级联与参考语料验证档位。
    pub const FULL_CASCADE: Self = Self {
        profile: CapabilityProfile::FullCascade,
    };

    /// 当前矩阵所属档位。
    pub const fn profile(self) -> CapabilityProfile {
        self.profile
    }

    /// 查询单个 CSS 属性的准入状态。
    pub const fn property_status(self, prop: PropertyId) -> CapabilityStatus {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return CapabilityStatus::Supported;
        }
        match prop {
            PropertyId::Custom(_) => CapabilityStatus::Supported,
            PropertyId::Standard(std_prop) => standard_property_status(std_prop),
        }
    }

    /// 按伪元素名称（如 `"before"`、`"::before"`）查询准入状态，不暴露内部解析器 AST。
    pub fn pseudo_element_name_status(self, name: &str) -> CapabilityStatus {
        let stripped = name.strip_prefix("::").unwrap_or(name);
        let pe = match stripped.to_ascii_lowercase().as_str() {
            "before" => PseudoElement::Before,
            "after" => PseudoElement::After,
            "placeholder" => PseudoElement::Placeholder,
            "selection" => PseudoElement::Selection,
            other => PseudoElement::Other(other.to_owned()),
        };
        self.pseudo_element_status(&pe)
    }

    /// 查询伪元素的准入状态（与落地顺序 S03 伪元素盒及永久边界一致）。
    pub(crate) fn pseudo_element_status(self, pe: &PseudoElement) -> CapabilityStatus {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return CapabilityStatus::Supported;
        }
        match pe {
            PseudoElement::Before
            | PseudoElement::After
            | PseudoElement::Placeholder
            | PseudoElement::Selection => CapabilityStatus::Deferred {
                step: "S03",
                reason: "pseudo-element boxes and painting are scheduled for step S03",
                suggestion: Some("render an explicit child element until S03 lands"),
            },
            PseudoElement::Other(_) | PseudoElement::Slotted(_) | PseudoElement::Chained(_, _) => {
                CapabilityStatus::Unsupported {
                    reason: "only `::before`, `::after`, `::placeholder`, and `::selection` are in ZenUI's model",
                    suggestion: "use an explicit child element or slot",
                }
            }
        }
    }

    /// 按原始 CSS 属性名查询准入状态（始终校验单个合法 CSS 标识符且不驻留未知名称，
    /// 防止非法/未知属性名污染全局属性驻留表，并与 [`Self::check_declaration_css`] 保持一致）。
    pub fn property_name_status(self, property: &str) -> CapabilityStatus {
        let Ok(tokens) = zenui_css::lexer::tokenize(property) else {
            return CapabilityStatus::Unsupported {
                reason: "invalid CSS property name",
                suggestion: "provide a single valid CSS property identifier",
            };
        };
        let [tok] = tokens.as_slice() else {
            return CapabilityStatus::Unsupported {
                reason: "CSS property name must be a single identifier",
                suggestion: "provide a single valid CSS property identifier without whitespace or delimiters",
            };
        };
        let zenui_css::lexer::CssToken::Ident(decoded) = &tok.token else {
            return CapabilityStatus::Unsupported {
                reason: "invalid CSS property name",
                suggestion: "provide a single valid CSS property identifier",
            };
        };
        if decoded == "--" {
            return CapabilityStatus::Unsupported {
                reason: "bare `--` is not a valid custom property name",
                suggestion: "use a custom property name with at least one character after `--`",
            };
        }
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return CapabilityStatus::Supported;
        }
        if PropertyId::is_valid_custom_name(decoded) {
            return CapabilityStatus::Supported;
        }
        let lower = if decoded.bytes().any(|b| b.is_ascii_uppercase()) {
            std::borrow::Cow::Owned(decoded.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(decoded.as_str())
        };
        match StandardProperty::from_css_name(lower.as_ref()) {
            Some(std_prop) => standard_property_status(std_prop),
            None => CapabilityStatus::Unsupported {
                reason: "unknown CSS property",
                suggestion: "check the property spelling or use a `--custom` property",
            },
        }
    }

    /// 按当前能力矩阵解析并静态求值 `@supports` 条件文本。
    ///
    /// 按 W3C CSS Conditional Rules Level 3 规范，`@supports (prop: val)` 仅对本引擎真实接受并实现
    /// 的声明返回 `true`；在 `FULL_CASCADE` 档位下覆盖全部 [`StandardProperty`] 与合法自定义属性
    /// （含 `var()`/`attr()` 替换语法校验），对未实现且在预级联阶段被丢弃的浏览器扩展属性
    /// （如 `view-transition-name`）诚实返回 `false`。
    ///
    /// # Errors
    ///
    /// 条件文本语法非法时返回 [`CapabilityError`]。
    pub fn evaluate_supports_css(self, condition: &str) -> Result<bool, CapabilityError> {
        let sel_profile = match self.profile {
            CapabilityProfile::Current => SelectorProfile::Restricted,
            CapabilityProfile::FullCascade => SelectorProfile::FullCascade,
        };
        let cond = parse_supports_condition(condition, sel_profile).map_err(|_| {
            CapabilityError::new(
                condition,
                CapabilityStatus::Unsupported {
                    reason: "invalid `@supports` condition",
                    suggestion: "provide a valid CSS declaration or `@supports` query such as `(display: flex)`",
                },
            )
        })?;
        Ok(self.evaluate_supports(&cond))
    }

    /// 按当前能力矩阵校验单条 CSS 声明（属性名 + 原始值文本）。
    ///
    /// 无论处于 `Current` 还是 `FullCascade` 档位，都会先校验属性名、顶层 `;` 与单声明语法；
    /// 仅在 `Current` 下进一步执行 S01 属性与值能力门禁。
    ///
    /// # Errors
    ///
    /// 属性名非法、声明解析失败、包含多条声明/非法 `!important` 或超出能力矩阵范围时返回 [`CapabilityError`]。
    pub fn check_declaration_css(self, property: &str, value: &str) -> Result<(), CapabilityError> {
        let prop_tokens = zenui_css::lexer::tokenize(property).map_err(|_| {
            CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason: "invalid CSS property name",
                    suggestion: "provide a single valid CSS property identifier",
                },
            )
        })?;
        let [prop_tok] = prop_tokens.as_slice() else {
            return Err(CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason: "CSS property name must be a single identifier",
                    suggestion: "provide a single valid CSS property identifier without whitespace or delimiters",
                },
            ));
        };
        let zenui_css::lexer::CssToken::Ident(decoded_prop) = &prop_tok.token else {
            return Err(CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason: "CSS property name must be a single identifier",
                    suggestion: "provide a single valid CSS property identifier",
                },
            ));
        };
        if decoded_prop == "--" {
            return Err(CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason: "bare `--` is not a valid custom property name",
                    suggestion: "use a custom property name with at least one character after `--`",
                },
            ));
        }
        if zenui_css::lexer::has_top_level_semicolon(value) {
            return Err(CapabilityError::new(
                format!("{property}: {value}"),
                CapabilityStatus::Unsupported {
                    reason: "declaration value cannot contain a top-level `;`",
                    suggestion: "provide a single valid CSS value without embedded `;`",
                },
            ));
        }
        let text = if decoded_prop.starts_with("--") {
            format!("{property}:{value}")
        } else {
            format!("{property}: {value}")
        };
        let parsed = match self.profile {
            CapabilityProfile::FullCascade => parse_inline_style_full_cascade(&text),
            CapabilityProfile::Current => parse_inline_style(&text),
        }
        .map_err(|_| {
            CapabilityError::new(
                text.clone(),
                CapabilityStatus::Unsupported {
                    reason: "malformed CSS declaration",
                    suggestion: "check the CSS property and value syntax",
                },
            )
        })?;
        if parsed.len() != 1
            || !parsed[0].property.eq_ignore_ascii_case(decoded_prop)
            || parsed[0].important
            || (!decoded_prop.starts_with("--")
                && matches!(parsed[0].value, zenui_css::value::CssValue::Empty))
        {
            return Err(CapabilityError::new(
                text,
                CapabilityStatus::Unsupported {
                    reason: "declaration must contain exactly one valid CSS property value",
                    suggestion: "provide a single valid CSS value without embedded `;` or `!important`",
                },
            ));
        }
        self.check_declaration(&parsed[0])
    }

    /// 按当前能力矩阵解析并校验内联 CSS 声明串（支持多条声明与 `!important`）。
    ///
    /// # Errors
    ///
    /// 声明解析失败或任一声明超出当前能力矩阵范围时返回 [`CapabilityError`]。
    pub fn check_inline_style_css(self, input: &str) -> Result<(), CapabilityError> {
        let decls = match self.profile {
            CapabilityProfile::FullCascade => parse_inline_style_full_cascade(input),
            CapabilityProfile::Current => parse_inline_style(input),
        }
        .map_err(|_| {
            CapabilityError::new(
                input,
                CapabilityStatus::Unsupported {
                    reason: "malformed inline CSS style",
                    suggestion: "check the inline CSS property and value syntax",
                },
            )
        })?;
        for decl in &decls {
            self.check_declaration(decl)?;
        }
        Ok(())
    }

    /// 按当前能力矩阵校验选择器列表文本。
    ///
    /// 当 `allow_nesting_selector` 为 `true` 时允许解析嵌套占位符 `&`（供 Tailwind 任意变体与嵌套规则使用），
    /// 但在 [`CapabilityProfile::Current`] 下仍严格执行 ZenUI 受限选择器结构、元素词表、伪类与伪元素准入校验。
    ///
    /// # Errors
    ///
    /// 选择器语法非法或包含超出当前矩阵的结构/元素/伪元素/伪类时返回 [`CapabilityError`]。
    pub fn check_selector_css(
        self,
        selector: &str,
        allow_nesting_selector: bool,
    ) -> Result<(), CapabilityError> {
        let profile =
            if allow_nesting_selector || matches!(self.profile, CapabilityProfile::FullCascade) {
                SelectorProfile::FullCascade
            } else {
                SelectorProfile::Restricted
            };
        let list = match self.profile {
            CapabilityProfile::Current => parse_selector_list_unforgiving(selector, profile),
            CapabilityProfile::FullCascade => parse_selector_list(selector, profile),
        }
        .map_err(|_| {
            CapabilityError::new(
                selector,
                CapabilityStatus::Unsupported {
                    reason: "unsupported or malformed CSS selector",
                    suggestion: "use a valid ZenUI selector syntax",
                },
            )
        })?;
        self.check_selector_list(&list)?;
        if matches!(self.profile, CapabilityProfile::Current) && allow_nesting_selector {
            check_restricted_selector_structure(&list, selector, false)?;
        }
        Ok(())
    }

    /// 按当前能力矩阵校验 `@media` 查询前奏文本。
    ///
    /// # Errors
    ///
    /// 查询语法非法或超出当前矩阵范围时返回 [`CapabilityError`]。
    pub fn check_media_query_css(self, query: &str) -> Result<(), CapabilityError> {
        let err = || {
            CapabilityError::new(
                query,
                CapabilityStatus::Unsupported {
                    reason: "unsupported or malformed `@media` query",
                    suggestion: "use supported `@media` range or preference features",
                },
            )
        };
        let list = match self.profile {
            CapabilityProfile::Current => {
                parse_media_query_list(query, SelectorProfile::Restricted).map_err(|_| err())?
            }
            CapabilityProfile::FullCascade => parse_media_query_list_full_cascade(query)
                .map_err(|_| err())?
                .ok_or_else(err)?,
        };
        self.check_rule_condition(&RuleCondition::Media(list))
    }

    /// 按当前能力矩阵校验 `@container` 查询前奏文本。
    ///
    /// # Errors
    ///
    /// 查询语法非法或超出当前矩阵范围时返回 [`CapabilityError`]。
    pub fn check_container_query_css(self, query: &str) -> Result<(), CapabilityError> {
        let cq = parse_container_query_list(query, SelectorProfile::FullCascade).map_err(|_| {
            CapabilityError::new(
                query,
                CapabilityStatus::Unsupported {
                    reason: "unsupported or malformed `@container` query",
                    suggestion: "use a supported width/inline-size `@container` query",
                },
            )
        })?;
        self.check_rule_condition(&RuleCondition::Container(cq))
    }

    /// 按当前能力矩阵解析并校验整张 CSS 样式表文本。
    ///
    /// # Errors
    ///
    /// 样式表解析失败或任一活动规则违反当前矩阵时返回 [`CapabilityError`]。
    pub fn check_stylesheet_css(self, css: &str) -> Result<(), CapabilityError> {
        let profile = match self.profile {
            CapabilityProfile::Current => SelectorProfile::Restricted,
            CapabilityProfile::FullCascade => SelectorProfile::FullCascade,
        };
        let sheet = parse_stylesheet(css, profile).map_err(|_| {
            CapabilityError::new(
                css,
                CapabilityStatus::Unsupported {
                    reason: "malformed CSS stylesheet",
                    suggestion: "check the stylesheet syntax against ZenUI's CSS grammar",
                },
            )
        })?;
        self.check_sheet(&sheet)
    }

    /// 按当前能力矩阵在展开期静态求值 `@supports` 条件。
    pub(crate) fn evaluate_supports(self, cond: &SupportsCondition) -> bool {
        if self.profile == CapabilityProfile::FullCascade {
            return super::matcher_conditions::eval_supports_condition(cond, self);
        }
        let sel_profile = SelectorProfile::Restricted;
        cond.evaluate(
            &|prop, val| {
                // CSS Conditional Rules Level 3 `<declaration>` 允许尾部 `!important`（与 Chrome 一致）；
                // 任何非尾部 `!important` 的顶层 `!`（如 `! bogus`、`!important bogus`）都会在 `parse_inline_style` 阶段失败。
                let escaped_prop = zenui_css::at_rule::escape_css_ident(prop);
                // 自定义属性保留 `val` 自身首尾空白，避免人为插入空格把 `(--x:)` 变成 `(--x: )`。
                let text = if prop.starts_with("--") {
                    format!("{escaped_prop}:{val}")
                } else {
                    format!("{escaped_prop}: {val}")
                };
                let Ok(decls) = parse_inline_style(&text) else {
                    return false;
                };
                decls.len() == 1 && self.check_declaration(&decls[0]).is_ok()
            },
            &|sel| {
                let Ok(list) = parse_selector_list(sel, sel_profile) else {
                    return false;
                };
                // CSS Conditional Rules Level 4：`selector(<complex-selector>)` 仅接受单个复杂选择器（与 Chrome 一致）。
                list.selectors.len() == 1 && self.check_selector_list(&list).is_ok()
            },
        )
    }

    /// 校验单条声明（属性名 + 值级与简写分量约束）。
    ///
    /// # Errors
    ///
    /// 属性或取值不在当前能力矩阵允许集合内时返回 [`CapabilityError`]。
    pub(crate) fn check_declaration(self, decl: &ParsedDeclaration) -> Result<(), CapabilityError> {
        self.check_property_and_value(&decl.property, &decl.value, &decl.raw_value)
    }

    fn check_property_and_value(
        self,
        property: &str,
        value: &CssValue,
        raw_value: &str,
    ) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        // 引擎核心保持 Tailwind 无关：parse 期放行任意合法自定义属性（不感知 `--tw-*` 前端约定）
        // 与单槽 `var()` 引用；跨声明 `var()` 展开后的能力重检在 resolve 阶段执行，
        // Tailwind 候选侧的 127 个 `--tw-*` 槽位门禁由 `zenui-tailwind` 前端层独立把关。
        if PropertyId::is_valid_custom_name(property) {
            zenui_css::value::validate_declaration_value_str(raw_value, false, true).map_err(
                |_| {
                    CapabilityError::new(
                        property,
                        CapabilityStatus::Unsupported {
                            reason: "malformed `var()` or `attr()` inside custom property value",
                            suggestion: "ensure every nested `var()` and `attr()` has valid syntax",
                        },
                    )
                },
            )?;
            return Ok(());
        }
        let lower = if property.bytes().any(|b| b.is_ascii_uppercase()) {
            std::borrow::Cow::Owned(property.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(property)
        };
        let Some(std_prop) = StandardProperty::from_css_name(lower.as_ref()) else {
            return Err(CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason: "unknown CSS property",
                    suggestion: "check the property spelling or use a `--custom` property",
                },
            ));
        };
        let status = standard_property_status(std_prop);
        if !status.is_supported() {
            return Err(CapabilityError::new(property, status));
        }
        check_property_value(std_prop, value, raw_value)
    }

    /// 在 `resolve` 阶段对完成 `var()` 代换后的标准声明执行能力矩阵重检。
    ///
    /// `FULL_CASCADE` 始终放行；`CURRENT` 下校验属性本身处于 S01 `Supported` 集合，
    /// 且代换后的值满足 S01 值级/简写分量门禁（其中 `animation` 走 `spin`/`pulse` 代换后白名单），
    /// 未通过时由调用方按 CSS Variables 1 判为计算值阶段失效（IACVT）。
    pub(crate) fn check_substituted_property_value(
        self,
        prop: StandardProperty,
        value: &CssValue,
        raw_value: &str,
    ) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        let status = standard_property_status(prop);
        if !status.is_supported() {
            return Err(CapabilityError::new(prop.css_name(), status));
        }
        if prop == StandardProperty::Animation {
            return super::capability_motion::check_substituted_s01_animation(value, raw_value);
        }
        check_property_value(prop, value, raw_value)
    }

    /// 校验选择器列表中的所有伪元素与伪类。
    ///
    /// # Errors
    ///
    /// 包含未支持或延后实现的伪元素/伪类时返回 [`CapabilityError`]。
    pub(crate) fn check_selector_list(self, list: &SelectorList) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        for sel in &list.selectors {
            self.check_complex_selector(sel)?;
        }
        Ok(())
    }

    fn check_complex_selector(self, sel: &ComplexSelector) -> Result<(), CapabilityError> {
        self.check_compound_selector(&sel.head)?;
        for (_, compound) in &sel.tail {
            self.check_compound_selector(compound)?;
        }
        Ok(())
    }

    fn check_compound_selector(self, compound: &CompoundSelector) -> Result<(), CapabilityError> {
        if let Some(pe) = &compound.pseudo_element {
            let status = self.pseudo_element_status(pe);
            if !status.is_supported() {
                let name = match pe {
                    PseudoElement::Before => "::before".to_owned(),
                    PseudoElement::After => "::after".to_owned(),
                    PseudoElement::Placeholder => "::placeholder".to_owned(),
                    PseudoElement::Selection => "::selection".to_owned(),
                    PseudoElement::Other(other) => format!("::{other}"),
                    PseudoElement::Slotted(_) => "::slotted(...)".to_owned(),
                    PseudoElement::Chained(_, _) => "::chained-pseudo-element".to_owned(),
                };
                return Err(CapabilityError::new(name, status));
            }
        }
        for simple in &compound.simples {
            if let SimpleSelector::PseudoClass(pc) = simple {
                match pc {
                    PseudoClass::Not(list)
                    | PseudoClass::Is(list)
                    | PseudoClass::Where(list)
                    | PseudoClass::NthChildOf(_, list)
                    | PseudoClass::NthLastChildOf(_, list) => {
                        for inner in list {
                            self.check_complex_selector(inner)?;
                        }
                    }
                    PseudoClass::Has(list) => {
                        for rel in list {
                            self.check_complex_selector(&rel.selector)?;
                        }
                    }
                    PseudoClass::Visited
                    | PseudoClass::Target
                    | PseudoClass::Autofill
                    | PseudoClass::AnyLink
                    | PseudoClass::Link => {
                        let css_name = match pc {
                            PseudoClass::Visited => ":visited",
                            PseudoClass::Target => ":target",
                            PseudoClass::Autofill => ":autofill",
                            PseudoClass::AnyLink => ":any-link",
                            _ => ":link",
                        };
                        return Err(CapabilityError::new(
                            css_name,
                            CapabilityStatus::Unsupported {
                                reason: "browser navigation/autofill pseudo-classes do not apply to native desktop widgets",
                                suggestion: "express widget state with `data-*` attributes or supported state pseudo-classes",
                            },
                        ));
                    }
                    PseudoClass::PopoverOpen => {
                        return Err(CapabilityError::new(
                            ":popover-open",
                            CapabilityStatus::Unsupported {
                                reason: "HTML `:popover-open` is outside ZenUI's selector model",
                                suggestion: "use `data-[state=open]` on overlay/popover roots",
                            },
                        ));
                    }
                    PseudoClass::Defined | PseudoClass::Modal | PseudoClass::Fullscreen => {
                        let css_name = match pc {
                            PseudoClass::Defined => ":defined",
                            PseudoClass::Modal => ":modal",
                            _ => ":fullscreen",
                        };
                        return Err(CapabilityError::new(
                            css_name,
                            CapabilityStatus::Unsupported {
                                reason: "HTML document/custom-element/top-layer pseudo-classes are outside ZenUI's selector model",
                                suggestion: "express widget or dialog state with `data-*` attributes or supported state pseudo-classes",
                            },
                        ));
                    }
                    PseudoClass::Vendor(name) => {
                        let reason = if name.starts_with('-') {
                            "browser vendor pseudo-classes do not apply to native desktop widgets"
                        } else {
                            "HTML media/cue/window runtime pseudo-classes do not apply to native desktop widgets"
                        };
                        return Err(CapabilityError::new(
                            format!(":{name}"),
                            CapabilityStatus::Unsupported {
                                reason,
                                suggestion: "use standard supported pseudo-classes or `data-*` attributes",
                            },
                        ));
                    }
                    PseudoClass::Lang(_) => {
                        return Err(CapabilityError::new(
                            ":lang(...)",
                            CapabilityStatus::Unsupported {
                                reason: "`:lang(...)` selector matching is outside ZenUI's restricted selector profile",
                                suggestion: "use explicit `data-*` attributes or `[lang=...]`",
                            },
                        ));
                    }
                    PseudoClass::Host
                    | PseudoClass::HostSelector(_)
                    | PseudoClass::HostContext(_) => {
                        return Err(CapabilityError::new(
                            ":host",
                            CapabilityStatus::Unsupported {
                                reason: "Shadow DOM `:host` does not apply in ZenUI's native widget tree",
                                suggestion: "target the component root with a `css!` class hook or `:scope`",
                            },
                        ));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// 校验单条规则条件（`@media`、`@container`、`@supports`、`@starting-style`）。
    ///
    /// # Errors
    ///
    /// 当条件超出当前能力矩阵允许范围时返回 [`CapabilityError`]。
    pub(crate) fn check_rule_condition(self, cond: &RuleCondition) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        check_rule_condition(cond)
    }

    /// 判断单条规则的全部 `@supports` 条件在当前能力矩阵下是否全部成立。
    ///
    /// 在 [`CapabilityProfile::FullCascade`] 下始终返回 `true`。S01 展开期与下沉期
    /// 必须跳过返回 `false` 的规则，确保静态不成立的 `@supports` 分支不会被应用。
    pub(crate) fn rule_supports_active(self, rule: &ParsedRule) -> bool {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return true;
        }
        let conditions = match rule {
            ParsedRule::Style { conditions, .. }
            | ParsedRule::Keyframes { conditions, .. }
            | ParsedRule::Property { conditions, .. } => conditions,
        };
        conditions.iter().all(|cond| match cond.as_ref() {
            RuleCondition::Supports(sup) => self.evaluate_supports(sup),
            _ => true,
        })
    }

    /// 校验单条解析后的规则（选择器 + 声明）。
    ///
    /// 若规则带有在当前矩阵下静态求值为 `false` 的 `@supports` 条件，该规则属于
    /// 展开期应丢弃的死分支，直接返回 `Ok(())`；调用方在编译或下沉样式表时应使用
    /// [`Self::check_and_prune_sheet`] 或先按 [`Self::rule_supports_active`] 过滤。
    ///
    /// # Errors
    ///
    /// 活动规则内任一条件、选择器或声明不满足当前能力矩阵时返回第一条 [`CapabilityError`]。
    pub(crate) fn check_rule(self, rule: &ParsedRule) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        if !self.rule_supports_active(rule) {
            return Ok(());
        }
        match rule {
            ParsedRule::Style {
                selector,
                declarations,
                conditions,
                layer,
            } => {
                if layer.is_some() {
                    return Err(CapabilityError::new(
                        "@layer",
                        CapabilityStatus::Unsupported {
                            reason: "`@layer` cascade layers require the full cascade profile",
                            suggestion: "use `CapabilityMatrix::FULL_CASCADE` or omit `@layer` under `CapabilityMatrix::CURRENT`",
                        },
                    ));
                }
                for cond in conditions.iter() {
                    check_rule_condition(cond.as_ref())?;
                }
                self.check_selector_list(selector)?;
                let has_dynamic_condition = conditions
                    .iter()
                    .any(|c| !matches!(c.as_ref(), RuleCondition::Supports(_)))
                    || selector_has_dynamic_condition(selector);
                for decl in declarations {
                    if has_dynamic_condition
                        && (decl.property.eq_ignore_ascii_case("container-type")
                            || decl.property.eq_ignore_ascii_case("container"))
                    {
                        return Err(CapabilityError::new(
                            decl.property.clone(),
                            CapabilityStatus::Unsupported {
                                reason: "`container-type` cannot be declared conditionally because container queries require a static containment graph",
                                suggestion: "declare `container-type` unconditionally on the element; only `container-name` or descendant styles may vary under conditions",
                            },
                        ));
                    }
                    self.check_declaration(decl)?;
                }
                Ok(())
            }
            ParsedRule::Keyframes {
                rule: kf,
                conditions,
            } => {
                for cond in conditions.iter() {
                    check_rule_condition(cond.as_ref())?;
                }
                Err(CapabilityError::new(
                    format!("@keyframes {}", kf.name),
                    CapabilityStatus::Deferred {
                        step: "S06",
                        reason: "custom `@keyframes` animations land in step S06",
                        suggestion: Some("use built-in `animate-spin` or `animate-pulse` in S01"),
                    },
                ))
            }
            ParsedRule::Property {
                rule,
                conditions,
                layer,
            } => {
                if layer.is_some() {
                    return Err(CapabilityError::new(
                        "@layer",
                        CapabilityStatus::Unsupported {
                            reason: "`@layer` cascade layers require the full cascade profile",
                            suggestion: "use `CapabilityMatrix::FULL_CASCADE` or omit `@layer` under `CapabilityMatrix::CURRENT`",
                        },
                    ));
                }
                for cond in conditions.iter() {
                    check_rule_condition(cond)?;
                }
                check_property_rule(rule)
            }
        }
    }

    /// 静态裁剪不成立的 `@supports` 规则并校验全部保留规则。
    ///
    /// 在 [`CapabilityProfile::Current`] 下会移除 [`Self::rule_supports_active`] 为
    /// `false` 的规则，再对剩余活动规则逐条执行 [`Self::check_rule`]。
    ///
    /// # Errors
    ///
    /// 任一活动规则不满足当前能力矩阵时返回第一条 [`CapabilityError`]。
    pub(crate) fn check_and_prune_sheet(
        self,
        sheet: &mut ParsedSheet,
    ) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        sheet.rules.retain(|rule| self.rule_supports_active(rule));
        sheet.rebuild_hooks();
        self.check_sheet(sheet)
    }

    /// 校验整张样式表（不修改表内容；调用方需配合 [`Self::rule_supports_active`] 或
    /// [`Self::check_and_prune_sheet`] 丢弃不成立的 `@supports` 分支）。
    ///
    /// # Errors
    ///
    /// 任一活动规则不满足当前能力矩阵时返回第一条 [`CapabilityError`]。
    pub(crate) fn check_sheet(self, sheet: &ParsedSheet) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        if !sheet.layer_decls.is_empty() || !sheet.layer_order.is_empty() {
            return Err(CapabilityError::new(
                "@layer",
                CapabilityStatus::Unsupported {
                    reason: "`@layer` cascade layers require the full cascade profile",
                    suggestion: "use `CapabilityMatrix::FULL_CASCADE` or omit `@layer` under `CapabilityMatrix::CURRENT`",
                },
            ));
        }
        for rule in &sheet.rules {
            self.check_rule(rule)?;
        }
        Ok(())
    }
}

/// 在允许 `&` 嵌套占位符的 `Current` 校验路径上补充强制执行 ZenUI 受限选择器结构边界：
/// 仅放行 ZenUI 元素词表、禁止 `:not/:is/:where` 内组合符，以及限制 `:has()` 仅用单个复合/子/紧邻兄弟选择器且不嵌套。
fn check_restricted_selector_structure(
    list: &SelectorList,
    raw_label: &str,
    in_has: bool,
) -> Result<(), CapabilityError> {
    for sel in &list.selectors {
        check_restricted_complex_structure(sel, raw_label, in_has)?;
    }
    Ok(())
}

fn check_restricted_complex_structure(
    sel: &ComplexSelector,
    raw_label: &str,
    in_has: bool,
) -> Result<(), CapabilityError> {
    check_restricted_compound_structure(&sel.head, raw_label, in_has)?;
    for (_, compound) in &sel.tail {
        check_restricted_compound_structure(compound, raw_label, in_has)?;
    }
    Ok(())
}

fn check_restricted_compound_structure(
    compound: &CompoundSelector,
    raw_label: &str,
    in_has: bool,
) -> Result<(), CapabilityError> {
    if let Some(ElementSelector::Tag(tag)) = &compound.element
        && !ZENUI_ELEMENTS.contains(&tag.as_str())
    {
        return Err(CapabilityError::new(
            raw_label,
            CapabilityStatus::Unsupported {
                reason: "selector references an HTML tag outside ZenUI's element vocabulary",
                suggestion: "use a ZenUI element (`view`, `text`, `button`, `checkbox`, `text-input`, `icon`, `image`, `overlay`, `form`) or a class/data selector",
            },
        ));
    }
    for simple in &compound.simples {
        if let SimpleSelector::PseudoClass(pc) = simple {
            match pc {
                PseudoClass::Not(items) | PseudoClass::Is(items) | PseudoClass::Where(items) => {
                    for item in items {
                        if !item.tail.is_empty() {
                            return Err(CapabilityError::new(
                                raw_label,
                                CapabilityStatus::Unsupported {
                                    reason: "combinators inside `:not()`/`:is()`/`:where()` are not allowed in ZenUI's restricted selector profile",
                                    suggestion: "move combinators outside the functional pseudo-class",
                                },
                            ));
                        }
                        check_restricted_complex_structure(item, raw_label, in_has)?;
                    }
                }
                PseudoClass::NthChildOf(_, _) | PseudoClass::NthLastChildOf(_, _) => {
                    return Err(CapabilityError::new(
                        raw_label,
                        CapabilityStatus::Unsupported {
                            reason: "`:nth-child(… of …)` is outside ZenUI's restricted selector profile",
                            suggestion: "use plain `:nth-child(An+B)` or class hooks in S01",
                        },
                    ));
                }
                PseudoClass::Has(rels) => {
                    if in_has {
                        return Err(CapabilityError::new(
                            raw_label,
                            CapabilityStatus::Unsupported {
                                reason: "nested `:has()` selectors are not supported",
                                suggestion: "flatten the `:has()` condition onto a single ancestor",
                            },
                        ));
                    }
                    for rel in rels {
                        if matches!(rel.leading, Some(Combinator::SubsequentSibling)) {
                            return Err(CapabilityError::new(
                                raw_label,
                                CapabilityStatus::Unsupported {
                                    reason: "general sibling `~` inside `:has()` is not supported",
                                    suggestion: "use descendant, child `>`, or next-sibling `+` inside `:has()`",
                                },
                            ));
                        }
                        if !rel.selector.tail.is_empty() {
                            return Err(CapabilityError::new(
                                raw_label,
                                CapabilityStatus::Unsupported {
                                    reason: "`:has()` only accepts a single compound selector, `> compound`, or `+ compound` in ZenUI",
                                    suggestion: "simplify the `:has()` argument to one compound selector",
                                },
                            ));
                        }
                        check_restricted_complex_structure(&rel.selector, raw_label, true)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// 判断选择器列表中是否包含动态条件（非 `:scope` 伪类、属性选择器或伪元素）。
///
/// 依据 ADR-0075 不变量 8：`container-type` 不可受条件控制。
fn selector_has_dynamic_condition(list: &SelectorList) -> bool {
    let compound_conditional = |c: &CompoundSelector| -> bool {
        c.pseudo_element.is_some()
            || c.simples.iter().any(|s| match s {
                SimpleSelector::Attribute(_) => true,
                SimpleSelector::PseudoClass(pc) => !matches!(pc, PseudoClass::Scope),
                _ => false,
            })
    };
    list.selectors.iter().any(|sel| {
        compound_conditional(&sel.head) || sel.tail.iter().any(|(_, c)| compound_conditional(c))
    })
}

/// 标准属性在 S01 生产档位下的静态能力映射（严格对齐 S01 引擎核心与 ADR 0073–0079 路线图）。
const fn standard_property_status(prop: StandardProperty) -> CapabilityStatus {
    use StandardProperty as P;
    match prop {
        // S01 引擎核心支持的属性（均匀圆角、均匀边框色/样式、逐边边框宽度、单阴影、2D 变换、具名容器查询等；
        // 逐节点 `direction`/`box-sizing` 随 S02 盒模型落地，`pointer-events` 随 S04 命中几何落地）
        P::Container
        | P::ContainerType
        | P::ContainerName
        | P::Position
        | P::Inset
        | P::InsetInline
        | P::InsetBlock
        | P::InsetInlineStart
        | P::InsetInlineEnd
        | P::InsetBlockStart
        | P::InsetBlockEnd
        | P::Top
        | P::Right
        | P::Bottom
        | P::Left
        | P::ZIndex
        | P::GridArea
        | P::GridColumn
        | P::GridColumnStart
        | P::GridColumnEnd
        | P::GridRow
        | P::GridRowStart
        | P::GridRowEnd
        | P::Display
        | P::AspectRatio
        | P::Height
        | P::MaxHeight
        | P::MinHeight
        | P::Width
        | P::MaxWidth
        | P::MinWidth
        | P::Flex
        | P::FlexShrink
        | P::FlexGrow
        | P::Translate
        | P::Scale
        | P::Rotate
        | P::Transform
        | P::Animation
        | P::Cursor
        | P::ScrollbarWidth
        | P::GridAutoColumns
        | P::GridAutoFlow
        | P::GridAutoRows
        | P::GridTemplateColumns
        | P::GridTemplateRows
        | P::FlexFlow
        | P::FlexDirection
        | P::FlexWrap
        | P::AlignItems
        | P::JustifyContent
        | P::Gap
        | P::ColumnGap
        | P::RowGap
        | P::AlignSelf
        | P::Overflow
        | P::OverflowX
        | P::OverflowY
        | P::BorderRadius
        | P::Border
        | P::BorderWidth
        | P::BorderInlineWidth
        | P::BorderBlockWidth
        | P::BorderInlineStartWidth
        | P::BorderInlineEndWidth
        | P::BorderBlockStartWidth
        | P::BorderBlockEndWidth
        | P::BorderTopWidth
        | P::BorderRightWidth
        | P::BorderBottomWidth
        | P::BorderLeftWidth
        | P::BorderStyle
        | P::BorderColor
        | P::Background
        | P::BackgroundColor
        | P::StrokeWidth
        | P::ObjectFit
        | P::ObjectPosition
        | P::Padding
        | P::PaddingInline
        | P::PaddingBlock
        | P::PaddingInlineStart
        | P::PaddingInlineEnd
        | P::PaddingBlockStart
        | P::PaddingBlockEnd
        | P::PaddingTop
        | P::PaddingRight
        | P::PaddingBottom
        | P::PaddingLeft
        | P::TextAlign
        | P::FontSize
        | P::LineHeight
        | P::FontWeight
        | P::LetterSpacing
        | P::TextWrap
        | P::TextWrapMode
        | P::OverflowWrap
        | P::WordBreak
        | P::TextOverflow
        | P::WhiteSpace
        | P::Color
        | P::TextDecoration
        | P::TextDecorationLine
        | P::Opacity
        | P::BoxShadow
        | P::Outline
        | P::OutlineWidth
        | P::OutlineStyle
        | P::OutlineOffset
        | P::OutlineColor
        | P::Transition
        | P::TransitionProperty
        | P::TransitionDuration
        | P::TransitionTimingFunction => CapabilityStatus::Supported,

        // S02：盒模型与布局词表补齐（margin、box-sizing、逐节点 direction、visibility、flex-basis、float/clear、order/place-*、字体族与配色方案）
        P::Direction => CapabilityStatus::Deferred {
            step: "S02",
            reason: "per-element `direction` inheritance lands with the S02 box model and logical-property cutover (S01 uses application-level `Direction`)",
            suggestion: Some("configure layout direction at the application/scene level in S01"),
        },
        P::BoxSizing => CapabilityStatus::Deferred {
            step: "S02",
            reason: "`box-sizing` lands with border-in-layout sizing and CSS defaults in step S02",
            suggestion: None,
        },
        P::FontFamily => CapabilityStatus::Deferred {
            step: "S02",
            reason: "per-element `font-family` selection lands with typography defaults in step S02",
            suggestion: None,
        },
        P::ColorScheme => CapabilityStatus::Deferred {
            step: "S02",
            reason: "per-element `color-scheme` resolution lands in step S02",
            suggestion: Some("configure light/dark mode at the application theme level in S01"),
        },
        P::Margin
        | P::MarginInline
        | P::MarginBlock
        | P::MarginInlineStart
        | P::MarginInlineEnd
        | P::MarginBlockStart
        | P::MarginBlockEnd
        | P::MarginTop
        | P::MarginRight
        | P::MarginBottom
        | P::MarginLeft => CapabilityStatus::Deferred {
            step: "S02",
            reason: "external margins are wired into layout in step S02",
            suggestion: Some("use `gap` on the parent container or `padding` in S01"),
        },
        P::Visibility => CapabilityStatus::Deferred {
            step: "S02",
            reason: "`visibility` inheritance and hit-test/UIA hiding land in step S02",
            suggestion: Some("use `display: none` or `opacity: 0` in S01"),
        },
        P::FlexBasis => CapabilityStatus::Deferred {
            step: "S02",
            reason: "`flex-basis` lands with the S02 layout sizing model",
            suggestion: Some("use `width` / `height` with `flex-grow` / `flex-shrink` in S01"),
        },
        P::Float | P::Clear => CapabilityStatus::Deferred {
            step: "S02",
            reason: "CSS float/clear layout is scheduled for step S02",
            suggestion: Some("use `display: flex` or `display: grid` in S01"),
        },
        P::Order
        | P::PlaceContent
        | P::PlaceItems
        | P::PlaceSelf
        | P::AlignContent
        | P::JustifyItems
        | P::JustifySelf => CapabilityStatus::Deferred {
            step: "S02",
            reason: "extended flex/grid alignment properties land in step S02",
            suggestion: Some("use `align-items`, `align-self`, or `justify-content` in S01"),
        },
        P::InlineSize
        | P::BlockSize
        | P::MinInlineSize
        | P::MaxInlineSize
        | P::MinBlockSize
        | P::MaxBlockSize
        | P::OverflowInline
        | P::OverflowBlock => CapabilityStatus::Deferred {
            step: "S02",
            reason: "logical sizing and overflow properties land with the S02 box model",
            suggestion: Some("use `width`/`height` and `overflow-x`/`overflow-y` in S01"),
        },
        P::GridTemplateAreas | P::GridTemplate | P::Grid => CapabilityStatus::Deferred {
            step: "S02",
            reason: "`grid-template-areas`, `grid-template`, and `grid` shorthands land in step S02",
            suggestion: Some(
                "use `grid-template-columns`, `grid-template-rows`, and `grid-auto-*` in S01",
            ),
        },

        // S03：绘制原语、逐角圆角、逐边颜色/样式、渐变、伪元素与排版扩展
        P::BorderStartStartRadius
        | P::BorderStartEndRadius
        | P::BorderEndEndRadius
        | P::BorderEndStartRadius
        | P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => CapabilityStatus::Deferred {
            step: "S03",
            reason: "per-corner border radii land in step S03",
            suggestion: Some("use uniform `border-radius` in S01"),
        },
        P::BorderInline
        | P::BorderBlock
        | P::BorderInlineStart
        | P::BorderInlineEnd
        | P::BorderBlockStart
        | P::BorderBlockEnd
        | P::BorderTop
        | P::BorderRight
        | P::BorderBottom
        | P::BorderLeft
        | P::BorderInlineColor
        | P::BorderBlockColor
        | P::BorderInlineStartColor
        | P::BorderInlineEndColor
        | P::BorderBlockStartColor
        | P::BorderBlockEndColor
        | P::BorderTopColor
        | P::BorderRightColor
        | P::BorderBottomColor
        | P::BorderLeftColor
        | P::BorderInlineStyle
        | P::BorderBlockStyle
        | P::BorderInlineStartStyle
        | P::BorderInlineEndStyle
        | P::BorderBlockStartStyle
        | P::BorderBlockEndStyle
        | P::BorderTopStyle
        | P::BorderRightStyle
        | P::BorderBottomStyle
        | P::BorderLeftStyle => CapabilityStatus::Deferred {
            step: "S03",
            reason: "per-side border colors and styles land in step S03",
            suggestion: Some(
                "use uniform `border-color`/`border-style` with per-side `border-*-width` in S01",
            ),
        },
        P::Content => CapabilityStatus::Deferred {
            step: "S03",
            reason: "generated content (`content` / `::before` / `::after`) lands in step S03",
            suggestion: Some("render an explicit child element in S01"),
        },
        P::BackgroundImage
        | P::BackgroundSize
        | P::BackgroundClip
        | P::BackgroundPosition
        | P::BackgroundPositionX
        | P::BackgroundPositionY
        | P::BackgroundRepeat
        | P::BackgroundOrigin
        | P::TransformOrigin
        | P::Fill
        | P::Stroke
        | P::ImageRendering => CapabilityStatus::Deferred {
            step: "S03",
            reason: "gradients, background image layers, and paint primitives land in step S03",
            suggestion: None,
        },
        P::TextIndent
        | P::WordSpacing
        | P::Font
        | P::FontFeatureSettings
        | P::FontVariationSettings
        | P::FontStyle
        | P::FontStretch
        | P::FontVariantCaps
        | P::FontVariantNumeric
        | P::TextTransform
        | P::TextShadow
        | P::TextDecorationColor
        | P::TextDecorationStyle
        | P::TextDecorationThickness
        | P::TextUnderlineOffset
        | P::Hyphens
        | P::WebkitHyphens
        | P::WhiteSpaceCollapse
        | P::TabSize
        | P::WebkitFontSmoothing
        | P::MozOsxFontSmoothing
        | P::WebkitLineClamp
        | P::WebkitBoxOrient
        | P::UserSelect
        | P::WebkitUserSelect
        | P::CaretColor
        | P::AccentColor
        | P::ForcedColorAdjust => CapabilityStatus::Deferred {
            step: "S03",
            reason: "extended typography, forced-colors painting, and text-input styling land in step S03",
            suggestion: None,
        },

        // S04：绘制组、层叠上下文、clip-path 与逐节点命中测试
        P::Isolation | P::ClipPath => CapabilityStatus::Deferred {
            step: "S04",
            reason: "paint groups, stacking isolation, and `clip-path` land in step S04",
            suggestion: Some("use `overflow: hidden` with `border-radius` in S01"),
        },
        P::PointerEvents => CapabilityStatus::Deferred {
            step: "S04",
            reason: "per-element inherited `pointer-events` hit-testing lands in step S04",
            suggestion: None,
        },

        // S05：滤镜与混合模式
        P::Filter | P::MixBlendMode | P::BackgroundBlendMode => CapabilityStatus::Deferred {
            step: "S05",
            reason: "filter layers and blend modes land in step S05",
            suggestion: Some("use `opacity` or `color-mix()` in S01"),
        },

        // S06：计算值动效、`@keyframes` 与滚动扩展
        P::TransitionBehavior
        | P::TransitionDelay
        | P::AnimationName
        | P::AnimationDuration
        | P::AnimationTimingFunction
        | P::AnimationDelay
        | P::AnimationIterationCount
        | P::AnimationDirection
        | P::AnimationFillMode
        | P::AnimationPlayState
        | P::AnimationTimeline
        | P::AnimationRange
        | P::AnimationRangeStart
        | P::AnimationRangeEnd
        | P::ScrollSnapType
        | P::ScrollSnapAlign
        | P::ScrollSnapStop
        | P::ScrollMargin
        | P::ScrollMarginInline
        | P::ScrollMarginBlock
        | P::ScrollMarginInlineStart
        | P::ScrollMarginInlineEnd
        | P::ScrollMarginBlockStart
        | P::ScrollMarginBlockEnd
        | P::ScrollMarginTop
        | P::ScrollMarginRight
        | P::ScrollMarginBottom
        | P::ScrollMarginLeft
        | P::ScrollPadding
        | P::ScrollPaddingInline
        | P::ScrollPaddingBlock
        | P::ScrollPaddingInlineStart
        | P::ScrollPaddingInlineEnd
        | P::ScrollPaddingBlockStart
        | P::ScrollPaddingBlockEnd
        | P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft
        | P::ScrollbarColor
        | P::ScrollbarGutter
        | P::OverscrollBehavior
        | P::OverscrollBehaviorInline
        | P::OverscrollBehaviorBlock
        | P::OverscrollBehaviorX
        | P::OverscrollBehaviorY
        | P::ScrollBehavior => CapabilityStatus::Deferred {
            step: "S06",
            reason: "extended animations and scroll behaviors land in step S06",
            suggestion: None,
        },

        // S07：增量发射与合成提示
        P::WillChange | P::Contain | P::All => CapabilityStatus::Deferred {
            step: "S07",
            reason: "compositing hints and `all` shorthand land in step S07",
            suggestion: None,
        },

        // S08：文本引擎宽度搜索扩展
        P::TextWrapStyle => CapabilityStatus::Deferred {
            step: "S08",
            reason: "typographic line balancing (`text-wrap-style`) is scheduled for step S08",
            suggestion: Some("use `text-wrap: wrap` or `text-wrap: nowrap` until S08"),
        },

        // S09：vello mask 与 backdrop-filter 扩展
        P::BackdropFilter | P::WebkitBackdropFilter => CapabilityStatus::Deferred {
            step: "S09",
            reason: "`backdrop-filter` requires vello backdrop support scheduled for step S09",
            suggestion: Some("use a translucent `background-color` via `color-mix(in oklab, ...)`"),
        },
        P::Mask
        | P::MaskImage
        | P::MaskComposite
        | P::MaskMode
        | P::MaskType
        | P::MaskSize
        | P::MaskClip
        | P::MaskPosition
        | P::MaskRepeat
        | P::MaskOrigin => CapabilityStatus::Deferred {
            step: "S09",
            reason: "CSS `mask-*` requires vello mask support scheduled for step S09",
            suggestion: Some("use `overflow: hidden` with `border-radius` until S09"),
        },

        // 永久不支持项：超出桌面盒/弹性/网格渲染模型
        P::TableLayout | P::CaptionSide | P::BorderCollapse | P::BorderSpacing => {
            CapabilityStatus::Unsupported {
                reason: "CSS table formatting contexts are not supported",
                suggestion: "use `display: grid` for tabular layouts",
            }
        }
        P::Columns
        | P::ColumnCount
        | P::ColumnWidth
        | P::ColumnHeight
        | P::ColumnWrap
        | P::BreakBefore
        | P::BreakInside
        | P::BreakAfter
        | P::BoxDecorationBreak => CapabilityStatus::Unsupported {
            reason: "CSS multi-column fragmentation is not supported",
            suggestion: "use `display: grid` with explicit columns",
        },
        P::ListStyle | P::ListStylePosition | P::ListStyleType | P::ListStyleImage => {
            CapabilityStatus::Unsupported {
                reason: "HTML list marker formatting is not supported",
                suggestion: "render list markers explicitly inside a flex row",
            }
        }
        P::BackgroundAttachment => CapabilityStatus::Unsupported {
            reason: "fixed/local background attachment scrolling is not supported",
            suggestion: "position a dedicated background layer explicitly",
        },
        P::Appearance
        | P::Resize
        | P::TouchAction
        | P::VerticalAlign
        | P::Zoom
        | P::FieldSizing => CapabilityStatus::Unsupported {
            reason: "browser-specific form/inline formatting controls do not apply in ZenUI",
            suggestion: "use flex/grid alignment (`align-items`, `justify-content`) and explicit sizing",
        },
    }
}

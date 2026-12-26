//! 声明式样式能力矩阵：统一定义当前渲染器准入边界、后续步骤项与永久拒绝项。
//!
//! 引擎核心本身使用完整 CSS 级联档位（[`CapabilityMatrix::FULL_CASCADE`]）以便对
//! Tailwind 4.3.5 与原始 CSS 语料做全量核对；生产作者面（`class`、`style="…"`、
//! `css!`）通过 [`CapabilityMatrix::CURRENT`] 在解析期统一把关：
//! 当前渲染器尚不能绘制/布局的属性、值、简写分量、伪类或伪元素都在这里返回结构化的
//! [`CapabilityError`]（含步骤编号与替代建议），绝不在布局或绘制期 `unimplemented!()`。

use std::fmt;
use std::sync::Arc;

use zenui_css::at_rule::{
    SupportsCondition, parse_container_query_list, parse_media_query_list,
    parse_media_query_list_full_cascade, parse_supports_condition,
};
use zenui_css::parser::{
    ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition, parse_inline_style,
    parse_inline_style_full_cascade_strict, parse_stylesheet,
};
use zenui_css::selector::{
    AttrCaseSensitivity, AttrMatcher, AttrNamespace, Combinator, ComplexSelector, CompoundSelector,
    ElementSelector, PseudoClass, PseudoElement, SelectorList, SelectorProfile, SimpleSelector,
    TextDirection, ZENUI_ELEMENTS, parse_selector_list,
    parse_selector_list_restricted_with_nesting, parse_selector_list_unforgiving,
};
use zenui_css::value::CssValue;

use super::capability_conditions::{check_property_rule, check_rule_condition};
use super::capability_props::{
    check_full_cascade_property_and_value, full_cascade_property_status, standard_property_status,
};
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
    /// 有界参考验证档位（ADR-0086 Tier-B）：专用于核对钉死版本 Tailwind 4.3.5 静态/工具/变体
    /// 向量、614 条 `corpus.json`、29 条 `raw-css.json` 与 S01–S10 规划属性，而非通用浏览器兼容契约。
    FullCascade,
}

/// 选择器结构校验模式（区分原始 CSS、允许 `&` 的嵌套任意变体以及前端下沉包裹选择器）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectorCheckMode {
    /// 原始 `CURRENT` CSS 样式表与未审核 `FULL_CASCADE` 样式表：严格对齐 `SelectorProfile::Restricted`。
    Strict,
    /// 允许嵌套占位符 `&`（如 Tailwind 任意变体校验），其余全部结构约束仍严格对齐 `Restricted`。
    StrictWithNesting,
    /// 前端规范化下沉产出的最终选择器：仅在 `:has()`/`:not()` 之外允许 `:is()`/`:where()` 含结构组合符，
    /// `:has()`/`:not()` 内部仅放行 3 个封闭继承状态原语（`[inert]` 与 `:dir(ltr|rtl)`/`[dir="ltr|rtl"]`），
    /// 始终拒绝 `&`、`\|=`、复合 `:not()`、无界/嵌套 `:has()` 与空列表。
    Lowered,
}

/// 声明式能力矩阵入口。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapabilityMatrix {
    profile: CapabilityProfile,
}

impl CapabilityMatrix {
    /// 当前阶段（S01）生产作者面的能力矩阵（ADR-0086 Tier-A）。
    pub const CURRENT: Self = Self {
        profile: CapabilityProfile::Current,
    };

    /// 有界参考语料与 Tailwind 4.3.5 验证档位（ADR-0086 Tier-B，非通用浏览器兼容契约）。
    pub const FULL_CASCADE: Self = Self {
        profile: CapabilityProfile::FullCascade,
    };

    /// 当前矩阵所属档位。
    pub const fn profile(self) -> CapabilityProfile {
        self.profile
    }

    /// 查询单个 CSS 属性的准入状态。
    pub const fn property_status(self, prop: PropertyId) -> CapabilityStatus {
        match prop {
            PropertyId::Custom(_) => CapabilityStatus::Supported,
            PropertyId::Standard(std_prop) => match self.profile {
                CapabilityProfile::Current => standard_property_status(std_prop),
                CapabilityProfile::FullCascade => full_cascade_property_status(std_prop),
            },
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
            | PseudoElement::Selection => CapabilityStatus::Supported,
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
        if PropertyId::is_valid_custom_name(decoded) {
            if decoded.len() > super::property::MAX_INTERNED_NAME_BYTES {
                return CapabilityStatus::Unsupported {
                    reason: "custom property name exceeds maximum byte length (1024 bytes)",
                    suggestion: "shorten the custom property name within ZenUI's size limits",
                };
            }
            return CapabilityStatus::Supported;
        }
        let lower = if decoded.bytes().any(|b| b.is_ascii_uppercase()) {
            std::borrow::Cow::Owned(decoded.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(decoded.as_str())
        };
        match StandardProperty::from_css_name(lower.as_ref()) {
            Some(std_prop) => match self.profile {
                CapabilityProfile::Current => standard_property_status(std_prop),
                CapabilityProfile::FullCascade => full_cascade_property_status(std_prop),
            },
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
    /// 无论处于 `Current` 还是 `FullCascade` 档位，都会校验属性名、顶层 `;`、单声明语法与
    /// 当前档位的真实支持集合：`Current` 执行 S01 生产子集门禁，`FullCascade` 与 `@supports`
    /// 及预级联过滤同源校验属性存在性、遗留供应商前缀拒绝与值文法。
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
            CapabilityProfile::FullCascade => parse_inline_style_full_cascade_strict(&text),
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

    /// 校验内联 `style="..."` 中的单条声明（在 `CURRENT` 下额外拒绝仅限 `::before`/`::after` 的 `content`）。
    pub(crate) fn check_inline_declaration(
        self,
        decl: &ParsedDeclaration,
    ) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::Current)
            && let Some(std_prop) =
                StandardProperty::from_css_name(&decl.property.to_ascii_lowercase())
        {
            check_target_property_constraints(std_prop, RuleTargetContext::INLINE)?;
        }
        self.check_declaration(decl)
    }

    /// 单源校验 `@keyframes` 停点内的单条声明（统一解析、下沉、`Resolve` 与二进制水合门禁）。
    pub(crate) fn check_keyframe_declaration(
        self,
        property: &str,
        value: &CssValue,
        raw_value: &str,
    ) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::Current)
            && let Some(std_prop) = StandardProperty::from_css_name(&property.to_ascii_lowercase())
        {
            check_target_property_constraints(std_prop, RuleTargetContext::INLINE)?;
        }
        self.check_property_and_value(property, value, raw_value)
    }

    /// 按当前能力矩阵解析并校验内联 CSS 声明串（支持多条声明与 `!important`）。
    ///
    /// # Errors
    ///
    /// 声明解析失败或任一声明超出当前能力矩阵范围时返回 [`CapabilityError`]。
    pub fn check_inline_style_css(self, input: &str) -> Result<(), CapabilityError> {
        let decls = match self.profile {
            CapabilityProfile::FullCascade => parse_inline_style_full_cascade_strict(input),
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
            self.check_inline_declaration(decl)?;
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
        let list = match self.profile {
            CapabilityProfile::Current => {
                if allow_nesting_selector {
                    parse_selector_list_restricted_with_nesting(selector)
                } else {
                    parse_selector_list_unforgiving(selector, SelectorProfile::Restricted)
                }
            }
            CapabilityProfile::FullCascade => {
                parse_selector_list(selector, SelectorProfile::FullCascade)
            }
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
        let mode = if allow_nesting_selector {
            SelectorCheckMode::StrictWithNesting
        } else {
            SelectorCheckMode::Strict
        };
        self.check_selector_list_with_mode(&list, mode)?;
        Ok(())
    }

    /// 校验前端（如 Tailwind 变体下沉）规范化产出的最终选择器列表。
    ///
    /// 与 [`Self::check_selector_css`] 的区别在于：仅在 `:has()`/`:not()` 之外允许下沉产物中
    /// 合法的顶层 `:is()`/`:where()` 结构组合符包裹（如 `:is(.a > *)`、祖先/兄弟状态包裹与
    /// 堆叠变体展开），在 `:has()`/`:not()` 内部仅放行 `[inert]` 与 `:dir(ltr|rtl)` 3 个封闭
    /// 继承状态原语，同时在 [`CapabilityProfile::Current`] 下严格阻断裸 `&`、命名空间、HTML 元素名、
    /// `|=`、复合 `:not()`、无界/多组合符/嵌套 `:has()`、空 `:is()`/`:where()`、`:nth-child(... of ...)`、
    /// 非法 `:dir(...)` 与全部未支持/延后伪类及伪元素。
    ///
    /// # Errors
    ///
    /// 选择器语法非法或包含超出当前矩阵的结构/元素/属性/伪类/伪元素时返回 [`CapabilityError`]。
    pub fn check_lowered_selector_css(self, selector: &str) -> Result<(), CapabilityError> {
        let list = match self.profile {
            CapabilityProfile::Current => {
                parse_selector_list_unforgiving(selector, SelectorProfile::FullCascade)
            }
            CapabilityProfile::FullCascade => {
                parse_selector_list(selector, SelectorProfile::FullCascade)
            }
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
        self.check_selector_list_with_mode(&list, SelectorCheckMode::Lowered)?;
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
            return check_full_cascade_property_and_value(property, value, raw_value);
        }
        // 引擎核心保持 Tailwind 无关：parse 期放行任意合法自定义属性（不感知 `--tw-*` 前端约定）
        // 与单槽 `var()` 引用；跨声明 `var()` 展开后的能力重检在 resolve 阶段执行，
        // Tailwind 候选侧的 127 个 `--tw-*` 槽位门禁由 `zenui-tailwind` 前端层独立把关。
        if PropertyId::is_valid_custom_name(property) {
            super::value::check_decl_deterministic_intern_limits(property, None, value, raw_value)
                .map_err(|reason| {
                    CapabilityError::new(
                        property,
                        CapabilityStatus::Unsupported {
                            reason,
                            suggestion: "shorten the custom property name or value within ZenUI's size limits",
                        },
                    )
                })?;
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
        check_property_value(std_prop, value, raw_value)?;
        super::value::check_decl_deterministic_intern_limits(
            property,
            Some(std_prop),
            value,
            raw_value,
        )
        .map_err(|reason| {
            CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason,
                    suggestion: "shorten the declaration value within ZenUI's size limits",
                },
            )
        })
    }

    /// 在 `resolve` 阶段对完成 `var()` 代换后的标准声明执行能力矩阵重检。
    ///
    /// `FULL_CASCADE` 仅拒绝明确不支持的遗留供应商前缀属性（值文法由下游求值器/简写展开负责）；
    /// `CURRENT` 下校验属性本身处于 S01 `Supported` 集合，且代换后的值满足 S01 值级/简写分量门禁
    /// （其中 `animation` 走 `spin`/`pulse` 代换后白名单），未通过时由调用方按 CSS Variables 1
    /// 判为计算值阶段失效（IACVT）。
    pub(crate) fn check_substituted_property_value(
        self,
        prop: StandardProperty,
        value: &CssValue,
        raw_value: &str,
    ) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            let status = full_cascade_property_status(prop);
            if !status.is_supported() {
                return Err(CapabilityError::new(prop.css_name(), status));
            }
            return Ok(());
        }
        let status = standard_property_status(prop);
        if !status.is_supported() {
            return Err(CapabilityError::new(prop.css_name(), status));
        }
        check_property_value(prop, value, raw_value)
    }

    /// 校验选择器列表中的所有结构约束、元素、属性、伪元素与伪类（默认 `Strict` 模式）。
    ///
    /// # Errors
    ///
    /// 包含未支持或延后实现的选择器结构/伪元素/伪类时返回 [`CapabilityError`]。
    pub(crate) fn check_selector_list(self, list: &SelectorList) -> Result<(), CapabilityError> {
        self.check_selector_list_with_mode(list, SelectorCheckMode::Strict)
    }

    /// 按指定 [`SelectorCheckMode`] 校验选择器列表。
    pub(crate) fn check_selector_list_with_mode(
        self,
        list: &SelectorList,
        mode: SelectorCheckMode,
    ) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        if list.selectors.is_empty() {
            return Err(CapabilityError::new(
                "(empty selector list)",
                CapabilityStatus::Unsupported {
                    reason: "empty or forgiving-pruned selector lists are outside ZenUI's restricted selector profile",
                    suggestion: "provide at least one valid ZenUI selector",
                },
            ));
        }
        for sel in &list.selectors {
            self.check_complex_selector(sel, mode, false, false, true)?;
        }
        Ok(())
    }

    fn check_complex_selector(
        self,
        sel: &ComplexSelector,
        mode: SelectorCheckMode,
        in_has: bool,
        in_not: bool,
        allow_subject_pe: bool,
    ) -> Result<(), CapabilityError> {
        let head_is_subject = sel.tail.is_empty();
        self.check_compound_selector(
            &sel.head,
            mode,
            in_has,
            in_not,
            allow_subject_pe && head_is_subject,
        )?;
        let last_idx = sel.tail.len().saturating_sub(1);
        for (idx, (_, compound)) in sel.tail.iter().enumerate() {
            self.check_compound_selector(
                compound,
                mode,
                in_has,
                in_not,
                allow_subject_pe && idx == last_idx,
            )?;
        }
        Ok(())
    }

    fn check_compound_selector(
        self,
        compound: &CompoundSelector,
        mode: SelectorCheckMode,
        in_has: bool,
        in_not: bool,
        allow_pseudo_element: bool,
    ) -> Result<(), CapabilityError> {
        if let Some(el) = &compound.element {
            match el {
                ElementSelector::Universal => {}
                ElementSelector::Tag(tag) => {
                    if !ZENUI_ELEMENTS.contains(&tag.to_ascii_lowercase().as_str()) {
                        return Err(CapabilityError::new(
                            tag.as_str(),
                            CapabilityStatus::Unsupported {
                                reason: "HTML or unknown element tags are outside ZenUI's widget vocabulary",
                                suggestion: "use a ZenUI widget element name (e.g. `view`, `text`, `button`) or a class selector",
                            },
                        ));
                    }
                }
                ElementSelector::AnyNamespaceUniversal
                | ElementSelector::AnyNamespaceTag(_)
                | ElementSelector::NoNamespaceUniversal
                | ElementSelector::NoNamespaceTag(_) => {
                    return Err(CapabilityError::new(
                        "namespace selector",
                        CapabilityStatus::Unsupported {
                            reason: "XML namespace selectors are outside ZenUI's selector model",
                            suggestion: "use plain ZenUI element or class selectors without namespace prefixes",
                        },
                    ));
                }
            }
        }
        if let Some(pe) = &compound.pseudo_element {
            let name = match pe {
                PseudoElement::Before => "::before".to_owned(),
                PseudoElement::After => "::after".to_owned(),
                PseudoElement::Placeholder => "::placeholder".to_owned(),
                PseudoElement::Selection => "::selection".to_owned(),
                PseudoElement::Other(other) => format!("::{other}"),
                PseudoElement::Slotted(_) => "::slotted(...)".to_owned(),
                PseudoElement::Chained(_, _) => "::chained-pseudo-element".to_owned(),
            };
            let status = self.pseudo_element_status(pe);
            if !status.is_supported() {
                return Err(CapabilityError::new(name, status));
            }
            if !allow_pseudo_element {
                return Err(CapabilityError::new(
                    name,
                    CapabilityStatus::Unsupported {
                        reason: "pseudo-elements are only allowed on the rightmost top-level subject compound (not inside `:is()`/`:where()`/`:not()`/`:has()` or non-subject compounds)",
                        suggestion: "place `::before`, `::after`, `::placeholder`, or `::selection` on the final selector subject",
                    },
                ));
            }
        }
        for simple in &compound.simples {
            if matches!(simple, SimpleSelector::Nesting)
                && mode != SelectorCheckMode::StrictWithNesting
            {
                return Err(CapabilityError::new(
                    "&",
                    CapabilityStatus::Unsupported {
                        reason: "unresolved nesting selector `&` is not allowed in top-level or lowered `CURRENT` selectors",
                        suggestion: "resolve `&` to a concrete ZenUI selector or use nesting inside a CSS rule block",
                    },
                ));
            }
            if let SimpleSelector::Attribute(attr) = simple {
                if attr.namespace != AttrNamespace::Default {
                    return Err(CapabilityError::new(
                        format!("[{}]", attr.name),
                        CapabilityStatus::Unsupported {
                            reason: "XML namespace attribute selectors are outside ZenUI's selector model",
                            suggestion: "use plain attribute selectors such as `[data-state=open]`",
                        },
                    ));
                }
                if matches!(attr.matcher, Some(AttrMatcher::DashMatch(_))) {
                    return Err(CapabilityError::new(
                        format!("[{}|=...]", attr.name),
                        CapabilityStatus::Unsupported {
                            reason: "attribute dash-match `|=` is outside ZenUI's restricted selector profile",
                            suggestion: "use `=`, `^=`, `~=`, `$=`, or `*=` attribute matchers",
                        },
                    ));
                }
            }
            if let SimpleSelector::PseudoClass(pc) = simple {
                match pc {
                    PseudoClass::Not(list) => {
                        if list.is_empty() {
                            return Err(CapabilityError::new(
                                ":not()",
                                CapabilityStatus::Unsupported {
                                    reason: "empty `:not()` selector list is outside ZenUI's restricted selector profile",
                                    suggestion: "provide at least one valid compound selector inside `:not(...)`",
                                },
                            ));
                        }
                        for inner in list {
                            if !inner.tail.is_empty() {
                                return Err(CapabilityError::new(
                                    ":not(...)",
                                    CapabilityStatus::Unsupported {
                                        reason: "`:not(...)` only accepts compound selectors in ZenUI's restricted selector profile",
                                        suggestion: "negate a single compound selector without combinators inside `:not(...)`",
                                    },
                                ));
                            }
                            self.check_complex_selector(inner, mode, in_has, true, false)?;
                        }
                    }
                    PseudoClass::Is(list) | PseudoClass::Where(list) => {
                        let fn_name = if matches!(pc, PseudoClass::Is(_)) {
                            ":is()"
                        } else {
                            ":where()"
                        };
                        if list.is_empty() {
                            return Err(CapabilityError::new(
                                fn_name,
                                CapabilityStatus::Unsupported {
                                    reason: "empty or forgiving-pruned `:is()`/`:where()` is outside ZenUI's restricted selector profile",
                                    suggestion: "provide at least one valid ZenUI selector branch",
                                },
                            ));
                        }
                        let allow_combinators = mode == SelectorCheckMode::Lowered
                            && ((!in_has && !in_not) || is_lowered_inherited_state_primitive(pc));
                        for inner in list {
                            if !allow_combinators && !inner.tail.is_empty() {
                                return Err(CapabilityError::new(
                                    fn_name,
                                    CapabilityStatus::Unsupported {
                                        reason: if in_has || in_not {
                                            "`:is()`/`:where()` with combinators cannot be nested inside `:has(...)` or `:not(...)` in ZenUI's restricted selector profile"
                                        } else {
                                            "`:is()`/`:where()` only accepts compound selectors in ZenUI's restricted selector profile"
                                        },
                                        suggestion: "avoid combinators inside `:is()`/`:where()` or keep them outside `:has(...)`/`:not(...)`",
                                    },
                                ));
                            }
                            self.check_complex_selector(inner, mode, in_has, in_not, false)?;
                        }
                    }
                    PseudoClass::NthChildOf(_, _) | PseudoClass::NthLastChildOf(_, _) => {
                        return Err(CapabilityError::new(
                            ":nth-child(... of ...)",
                            CapabilityStatus::Unsupported {
                                reason: "`:nth-child(... of S)` selector filtering is outside ZenUI's restricted selector profile",
                                suggestion: "use plain `:nth-child(An+B)` or class-based styling",
                            },
                        ));
                    }
                    PseudoClass::Dir(TextDirection::Other) => {
                        return Err(CapabilityError::new(
                            ":dir(...)",
                            CapabilityStatus::Unsupported {
                                reason: "`:dir(...)` only accepts `ltr` or `rtl` in ZenUI",
                                suggestion: "use `:dir(ltr)` or `:dir(rtl)`",
                            },
                        ));
                    }
                    PseudoClass::Has(list) => {
                        if in_has {
                            return Err(CapabilityError::new(
                                ":has(:has(...))",
                                CapabilityStatus::Unsupported {
                                    reason: "nested `:has()` inside `:has()` is forbidden",
                                    suggestion: "remove nested `:has()` selectors",
                                },
                            ));
                        }
                        if list.is_empty() {
                            return Err(CapabilityError::new(
                                ":has()",
                                CapabilityStatus::Unsupported {
                                    reason: "empty `:has()` selector list is outside ZenUI's restricted selector profile",
                                    suggestion: "provide at least one bounded relative selector inside `:has(...)`",
                                },
                            ));
                        }
                        for rel in list {
                            if rel.leading == Some(Combinator::SubsequentSibling)
                                || !rel.selector.tail.is_empty()
                            {
                                return Err(CapabilityError::new(
                                    ":has(...)",
                                    CapabilityStatus::Unsupported {
                                        reason: "`:has()` in ZenUI's restricted selector profile only allows a single compound selector with optional `>` or `+` combinator",
                                        suggestion: "use `:has(.a)`, `:has(> .a)`, or `:has(+ .a)` without `~` or chained combinators",
                                    },
                                ));
                            }
                            self.check_complex_selector(&rel.selector, mode, true, in_not, false)?;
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
                    PseudoClass::Default
                    | PseudoClass::UserValid
                    | PseudoClass::UserInvalid
                    | PseudoClass::Inert => {
                        let name = match pc {
                            PseudoClass::Default => ":default",
                            PseudoClass::UserValid => ":user-valid",
                            PseudoClass::UserInvalid => ":user-invalid",
                            PseudoClass::Inert => ":inert",
                            _ => unreachable!(),
                        };
                        return Err(CapabilityError::new(
                            name,
                            CapabilityStatus::Unsupported {
                                reason: "this pseudo-class has no committed semantic fact in ZenUI's S01 snapshot",
                                suggestion: "use explicit `data-*` attributes or supported interactive/form pseudo-classes",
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
    pub(crate) fn check_rule_with_selector_mode(
        self,
        rule: &ParsedRule,
        selector_mode: SelectorCheckMode,
    ) -> Result<(), CapabilityError> {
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
                    return Err(layer_unsupported_error());
                }
                for cond in conditions.iter() {
                    check_rule_condition(cond.as_ref())?;
                }
                self.check_selector_list_with_mode(selector, selector_mode)?;
                let target_ctx = RuleTargetContext::from_rule(conditions, selector, false);
                for decl in declarations {
                    if let Some(std_prop) =
                        StandardProperty::from_css_name(&decl.property.to_ascii_lowercase())
                    {
                        check_target_property_constraints(std_prop, target_ctx)?;
                    }
                    self.check_declaration(decl)?;
                }
                Ok(())
            }
            ParsedRule::Keyframes {
                rule: kf,
                conditions,
                layer,
            } => {
                if layer.is_some() {
                    return Err(layer_unsupported_error());
                }
                for cond in conditions.iter() {
                    check_rule_condition(cond.as_ref())?;
                }
                for stop in &kf.stops {
                    for (prop, raw_val, val) in &stop.declarations {
                        self.check_keyframe_declaration(prop, val, raw_val)?;
                    }
                }
                Ok(())
            }
            ParsedRule::Property {
                rule,
                conditions,
                layer,
            } => {
                if layer.is_some() {
                    return Err(layer_unsupported_error());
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
        self.check_and_prune_sheet_with_selector_mode(sheet, SelectorCheckMode::Strict)
    }

    /// 按指定 [`SelectorCheckMode`] 静态裁剪并校验样式表能力门禁（不把单表关系复合容量上限折叠为 `CapabilityError`，
    /// 使样式表构造器在后续暂存阶段统一返回 [`super::sheet::SheetParseError::RelationCapacity`]）。
    pub(crate) fn check_and_prune_sheet_with_selector_mode(
        self,
        sheet: &mut ParsedSheet,
        selector_mode: SelectorCheckMode,
    ) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return super::capability_props::check_full_cascade_sheet_resource_limits(sheet, false);
        }
        sheet.rules.retain(|rule| self.rule_supports_active(rule));
        sheet.rebuild_hooks();
        self.check_sheet_capabilities(sheet, selector_mode)
    }

    /// 校验整张样式表（含能力门禁与单表关系复合容量上限；不修改表内容）。
    ///
    /// # Errors
    ///
    /// 任一活动规则不满足当前能力矩阵或单表关系复合总数超限时返回第一条 [`CapabilityError`]。
    pub(crate) fn check_sheet(self, sheet: &ParsedSheet) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return super::capability_props::check_full_cascade_sheet_resource_limits(sheet, true);
        }
        self.check_sheet_capabilities(sheet, SelectorCheckMode::Strict)?;
        self.check_sheet_relation_capacity(sheet)
    }

    fn check_sheet_capabilities(
        self,
        sheet: &ParsedSheet,
        selector_mode: SelectorCheckMode,
    ) -> Result<(), CapabilityError> {
        if !sheet.layer_decls.is_empty() || !sheet.layer_order.is_empty() {
            return Err(layer_unsupported_error());
        }
        for rule in &sheet.rules {
            if !self.rule_supports_active(rule) {
                continue;
            }
            self.check_rule_with_selector_mode(rule, selector_mode)?;
        }
        Ok(())
    }

    fn check_sheet_relation_capacity(self, sheet: &ParsedSheet) -> Result<(), CapabilityError> {
        let mut staged_relations = super::deps::StagedRelationCompounds::default();
        for rule in &sheet.rules {
            if !self.rule_supports_active(rule) {
                continue;
            }
            if let ParsedRule::Style {
                selector,
                declarations,
                conditions,
                ..
            } = rule
                && !declarations.is_empty()
            {
                staged_relations
                    .stage_rule(selector, conditions, false)
                    .map_err(|_| {
                        CapabilityError::new(
                            "stylesheet",
                            CapabilityStatus::Unsupported {
                                reason: "stylesheet exceeds maximum unique relation compound count (4096)",
                                suggestion: "reduce the number of distinct relation selector compounds in the stylesheet",
                            },
                        )
                    })?;
            }
        }
        Ok(())
    }
}

/// 规则或内联声明的目标上下文，供编译期与解析期 `CapabilityMatrix::CURRENT` 单源复用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RuleTargetContext {
    pub(super) has_dynamic_condition: bool,
    pub(super) targets_generated_pseudo: bool,
}

impl RuleTargetContext {
    pub(super) const INLINE: Self = Self {
        has_dynamic_condition: false,
        targets_generated_pseudo: false,
    };

    pub(super) fn from_rule(
        conditions: &[Arc<RuleCondition>],
        selector: &SelectorList,
        match_subject_directly: bool,
    ) -> Self {
        let has_dynamic_condition = conditions
            .iter()
            .any(|c| !matches!(c.as_ref(), RuleCondition::Supports(_)))
            || (!match_subject_directly && selector_has_dynamic_condition(selector));
        let targets_generated_pseudo =
            !match_subject_directly && selector_targets_generated_pseudo(selector);
        Self {
            has_dynamic_condition,
            targets_generated_pseudo,
        }
    }
}

pub(super) fn layer_unsupported_error() -> CapabilityError {
    CapabilityError::new(
        "@layer",
        CapabilityStatus::Unsupported {
            reason: "`@layer` cascade layers require the full cascade profile",
            suggestion: "use `CapabilityMatrix::FULL_CASCADE` or omit `@layer` under `CapabilityMatrix::CURRENT`",
        },
    )
}

pub(super) fn dynamic_container_type_error(prop: StandardProperty) -> CapabilityError {
    CapabilityError::new(
        prop.css_name(),
        CapabilityStatus::Unsupported {
            reason: "`container-type` cannot be declared conditionally because container queries require a static containment graph",
            suggestion: "declare `container-type` unconditionally on the element; only `container-name` or descendant styles may vary under conditions",
        },
    )
}

pub(super) fn content_requires_generated_pseudo_error() -> CapabilityError {
    CapabilityError::new(
        "content",
        CapabilityStatus::Unsupported {
            reason: "`content` is only supported on `::before` and `::after` generated pseudo-elements under `CapabilityMatrix::CURRENT`",
            suggestion: "declare `content` inside a `::before` or `::after` rule (or use Tailwind `before:content-[...]` / `after:content-[...]`)",
        },
    )
}

/// 判断选择器列表中每个分支的主体复合选择器是否均命中 `::before` 或 `::after` 生成伪元素。
pub(super) fn selector_targets_generated_pseudo(selector: &SelectorList) -> bool {
    !selector.selectors.is_empty()
        && selector.selectors.iter().all(|sel| {
            matches!(
                sel.tail.last().map_or(&sel.head, |(_, c)| c).pseudo_element,
                Some(PseudoElement::Before | PseudoElement::After)
            )
        })
}

/// 单源校验 `CURRENT` 下依赖声明目标上下文的标准属性约束（动态 `container-type`/`container` 与
/// 仅限 `::before`/`::after` 的 `content`），避免编译期、解析期与内联入口分叉。
pub(super) fn check_target_property_constraints(
    std_prop: StandardProperty,
    ctx: RuleTargetContext,
) -> Result<(), CapabilityError> {
    if ctx.has_dynamic_condition
        && matches!(
            std_prop,
            StandardProperty::ContainerType | StandardProperty::Container
        )
    {
        return Err(dynamic_container_type_error(std_prop));
    }
    if !ctx.targets_generated_pseudo && std_prop == StandardProperty::Content {
        return Err(content_requires_generated_pseudo_error());
    }
    Ok(())
}

/// 判断选择器列表中是否包含动态条件（非 `:scope` 伪类、属性选择器或伪元素）。
///
/// 依据 ADR-0075 不变量 8：`container-type` 不可受条件控制。
pub(super) fn selector_has_dynamic_condition(list: &SelectorList) -> bool {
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

/// 精确识别前端在 `:has()`/`:not()` 内下沉继承状态时允许放行的 3 个封闭 AST 原语：
/// `:is([inert], [inert] *)`、`:where(:dir(ltr), [dir="ltr"], [dir="ltr"] *)` 与
/// `:where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)`。
fn is_lowered_inherited_state_primitive(pc: &PseudoClass) -> bool {
    match pc {
        PseudoClass::Is(list) => {
            matches!(
                list.as_slice(),
                [first, second]
                    if first.tail.is_empty()
                        && is_inert_attr_compound(&first.head)
                        && is_inert_attr_compound(&second.head)
                        && is_descendant_universal_tail(&second.tail)
            )
        }
        PseudoClass::Where(list) => {
            let [first, second, third] = list.as_slice() else {
                return false;
            };
            let Some(dir) = dir_pseudo_direction(&first.head) else {
                return false;
            };
            first.tail.is_empty()
                && second.tail.is_empty()
                && is_dir_attr_compound(&second.head, dir)
                && is_dir_attr_compound(&third.head, dir)
                && is_descendant_universal_tail(&third.tail)
        }
        _ => false,
    }
}

fn is_inert_attr_compound(c: &CompoundSelector) -> bool {
    c.element.is_none()
        && c.pseudo_element.is_none()
        && matches!(
            c.simples.as_slice(),
            [SimpleSelector::Attribute(attr)]
                if attr.namespace == AttrNamespace::Default
                    && attr.name == "inert"
                    && attr.matcher.is_none()
                    && attr.case_sensitivity == AttrCaseSensitivity::Default
        )
}

fn dir_pseudo_direction(c: &CompoundSelector) -> Option<&'static str> {
    if c.element.is_some() || c.pseudo_element.is_some() {
        return None;
    }
    match c.simples.as_slice() {
        [SimpleSelector::PseudoClass(PseudoClass::Dir(TextDirection::Ltr))] => Some("ltr"),
        [SimpleSelector::PseudoClass(PseudoClass::Dir(TextDirection::Rtl))] => Some("rtl"),
        _ => None,
    }
}

fn is_dir_attr_compound(c: &CompoundSelector, expected: &str) -> bool {
    c.element.is_none()
        && c.pseudo_element.is_none()
        && matches!(
            c.simples.as_slice(),
            [SimpleSelector::Attribute(attr)]
                if attr.namespace == AttrNamespace::Default
                    && attr.name == "dir"
                    && matches!(&attr.matcher, Some(AttrMatcher::Exact(val)) if val == expected)
                    && attr.case_sensitivity == AttrCaseSensitivity::Default
        )
}

fn is_descendant_universal_tail(tail: &[(Combinator, CompoundSelector)]) -> bool {
    matches!(
        tail,
        [(Combinator::Descendant, c)]
            if c.element == Some(ElementSelector::Universal)
                && c.simples.is_empty()
                && c.pseudo_element.is_none()
    )
}

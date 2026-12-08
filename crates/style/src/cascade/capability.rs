//! 声明式样式能力矩阵：统一定义当前渲染器准入边界、后续步骤项与永久拒绝项。
//!
//! 引擎核心本身使用完整 CSS 级联档位（[`CapabilityMatrix::FULL_CASCADE`]）以便对
//! Tailwind 4.3.5 与原始 CSS 语料做全量核对；生产作者面（`class`、`style="…"`、
//! `css!`）通过 [`CapabilityMatrix::CURRENT`] 在解析期统一把关：
//! 当前渲染器尚不能绘制/布局的属性、值、伪类或伪元素都在这里返回结构化的
//! [`CapabilityError`]（含替代建议），绝不在布局或绘制期 `unimplemented!()`。

use std::fmt;

use zenui_css::parser::{ParsedDeclaration, ParsedRule, ParsedSheet};
use zenui_css::selector::{
    ComplexSelector, CompoundSelector, PseudoClass, PseudoElement, SelectorList, SimpleSelector,
};
use zenui_css::value::{CssValue, ListSeparator};

use super::property::{PropertyId, StandardProperty};

/// 单项能力在某档位下的准入状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CapabilityStatus {
    /// 当前档位已支持并可进入布局或绘制。
    Supported,
    /// 属于已规划的后续步骤，在当前阶段于解析期显式拒绝。
    Deferred {
        /// 预计落地阶段标签（如 `"S02"`、`"S04"`）。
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
    /// 生产作者面：严格匹配当前 `zenui-render` 场景与布局的实际能力。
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
            PropertyId::Unknown(_) => CapabilityStatus::Unsupported {
                reason: "unknown CSS property",
                suggestion: "check the property spelling or use a `--custom` property",
            },
            PropertyId::Standard(std_prop) => standard_property_status(std_prop),
        }
    }

    /// 查询伪元素的准入状态。
    pub fn pseudo_element_status(self, pe: &PseudoElement) -> CapabilityStatus {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return CapabilityStatus::Supported;
        }
        match pe {
            PseudoElement::Before
            | PseudoElement::After
            | PseudoElement::Placeholder
            | PseudoElement::Selection => CapabilityStatus::Deferred {
                step: "S04",
                reason: "pseudo-element generation and painting are scheduled for step S04",
                suggestion: Some("render an explicit child element until S04 lands"),
            },
            PseudoElement::Other(_) => CapabilityStatus::Unsupported {
                reason: "only `::before`, `::after`, `::placeholder`, and `::selection` are in ZenUI's model",
                suggestion: "use an explicit child element or slot",
            },
        }
    }

    /// 校验单条声明（属性名 + 值级约束）。
    ///
    /// # Errors
    ///
    /// 属性或取值不在当前能力矩阵允许集合内时返回 [`CapabilityError`]。
    pub fn check_declaration(self, decl: &ParsedDeclaration) -> Result<(), CapabilityError> {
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
        let prop = match PropertyId::try_from_css_name(property) {
            Ok(p) => p,
            Err(_) => {
                return Err(CapabilityError::new(
                    property,
                    CapabilityStatus::Unsupported {
                        reason: "property interner capacity reached",
                        suggestion: "reduce the number of distinct dynamic property names",
                    },
                ));
            }
        };
        let status = self.property_status(prop);
        if !status.is_supported() {
            return Err(CapabilityError::new(property, status));
        }
        if let PropertyId::Standard(std_prop) = prop {
            check_property_value(std_prop, value, raw_value)?;
        }
        Ok(())
    }

    /// 校验选择器列表中的所有伪元素与伪类。
    ///
    /// # Errors
    ///
    /// 包含未支持或延后实现的伪元素/伪类时返回 [`CapabilityError`]。
    pub fn check_selector_list(self, list: &SelectorList) -> Result<(), CapabilityError> {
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
                };
                return Err(CapabilityError::new(name, status));
            }
        }
        for simple in &compound.simples {
            if let SimpleSelector::PseudoClass(pc) = simple {
                match pc {
                    PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
                        for inner in list {
                            self.check_complex_selector(inner)?;
                        }
                    }
                    PseudoClass::Has(list) => {
                        for rel in list {
                            self.check_complex_selector(&rel.selector)?;
                        }
                    }
                    PseudoClass::Visited | PseudoClass::Target | PseudoClass::Autofill => {
                        return Err(CapabilityError::new(
                            format!(":{pc:?}").to_ascii_lowercase(),
                            CapabilityStatus::Unsupported {
                                reason: "browser navigation/autofill pseudo-classes do not apply to native desktop widgets",
                                suggestion: "express widget state with `data-*` attributes or supported state pseudo-classes",
                            },
                        ));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// 校验单条解析后的规则（选择器 + 声明）。
    ///
    /// # Errors
    ///
    /// 规则内任一选择器或声明不满足当前能力矩阵时返回第一条 [`CapabilityError`]。
    pub fn check_rule(self, rule: &ParsedRule) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        match rule {
            ParsedRule::Style {
                selector,
                declarations,
                ..
            } => {
                self.check_selector_list(selector)?;
                for decl in declarations {
                    self.check_declaration(decl)?;
                }
                Ok(())
            }
            ParsedRule::Keyframes(kf) => {
                for stop in &kf.stops {
                    for (prop, raw_val, val) in &stop.declarations {
                        self.check_property_and_value(prop, val, raw_val)?;
                    }
                }
                Ok(())
            }
            ParsedRule::Property(_) => Ok(()),
        }
    }

    /// 校验整张样式表。
    ///
    /// # Errors
    ///
    /// 任一规则不满足当前能力矩阵时返回第一条 [`CapabilityError`]。
    pub fn check_sheet(self, sheet: &ParsedSheet) -> Result<(), CapabilityError> {
        if matches!(self.profile, CapabilityProfile::FullCascade) {
            return Ok(());
        }
        for rule in &sheet.rules {
            self.check_rule(rule)?;
        }
        Ok(())
    }
}

/// 标准属性在 S01 生产档位下的静态能力映射（与 `zenui-render` 场景绘制/布局一一对应）。
const fn standard_property_status(prop: StandardProperty) -> CapabilityStatus {
    use StandardProperty as P;
    match prop {
        // S01 已有布局、盒模型、绘制、排版与过渡能力
        P::Direction
        | P::Container
        | P::ContainerType
        | P::ContainerName
        | P::PointerEvents
        | P::Visibility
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
        | P::GridColumn
        | P::GridColumnStart
        | P::GridColumnEnd
        | P::GridRow
        | P::GridRowStart
        | P::GridRowEnd
        | P::BoxSizing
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
        | P::FlexBasis
        | P::Translate
        | P::Scale
        | P::Rotate
        | P::Transform
        | P::Animation
        | P::AnimationName
        | P::AnimationDuration
        | P::AnimationTimingFunction
        | P::AnimationDelay
        | P::AnimationIterationCount
        | P::Cursor
        | P::ScrollbarWidth
        | P::GridAutoColumns
        | P::GridAutoFlow
        | P::GridAutoRows
        | P::GridTemplateColumns
        | P::GridTemplateRows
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
        | P::BorderStartStartRadius
        | P::BorderStartEndRadius
        | P::BorderEndEndRadius
        | P::BorderEndStartRadius
        | P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius
        | P::Border
        | P::BorderTop
        | P::BorderRight
        | P::BorderBottom
        | P::BorderLeft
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
        | P::BorderInlineStyle
        | P::BorderBlockStyle
        | P::BorderInlineStartStyle
        | P::BorderInlineEndStyle
        | P::BorderBlockStartStyle
        | P::BorderBlockEndStyle
        | P::BorderTopStyle
        | P::BorderRightStyle
        | P::BorderBottomStyle
        | P::BorderLeftStyle
        | P::BorderColor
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
        | P::FontFamily
        | P::FontSize
        | P::LineHeight
        | P::FontWeight
        | P::LetterSpacing
        | P::TextWrap
        | P::TextWrapMode
        | P::OverflowWrap
        | P::WordBreak
        | P::TextOverflow
        | P::Color
        | P::TextDecoration
        | P::TextDecorationLine
        | P::WebkitLineClamp
        | P::ColorScheme
        | P::Opacity
        | P::BoxShadow
        | P::Outline
        | P::OutlineWidth
        | P::OutlineStyle
        | P::OutlineOffset
        | P::OutlineColor
        | P::Transition
        | P::TransitionProperty
        | P::TransitionDelay
        | P::TransitionDuration
        | P::TransitionTimingFunction
        | P::ForcedColorAdjust => CapabilityStatus::Supported,

        // S02：布局模型扩展（margin、order、place-*、justify-items/self、align-content）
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

        // S03：排版与文本控件扩展
        P::TextIndent
        | P::FontFeatureSettings
        | P::FontStyle
        | P::FontStretch
        | P::FontVariantNumeric
        | P::TextTransform
        | P::TextShadow
        | P::TextDecorationColor
        | P::TextDecorationStyle
        | P::TextDecorationThickness
        | P::TextUnderlineOffset
        | P::Hyphens
        | P::WebkitHyphens
        | P::WhiteSpace
        | P::WhiteSpaceCollapse
        | P::TabSize
        | P::WebkitFontSmoothing
        | P::MozOsxFontSmoothing
        | P::WebkitBoxOrient
        | P::UserSelect
        | P::WebkitUserSelect
        | P::CaretColor
        | P::AccentColor => CapabilityStatus::Deferred {
            step: "S03",
            reason: "extended typography and text-input styling land in step S03",
            suggestion: None,
        },

        // S04：伪元素与生成内容
        P::Content => CapabilityStatus::Deferred {
            step: "S04",
            reason: "generated content (`content` / `::before` / `::after`) lands in step S04",
            suggestion: Some("render an explicit child element in S01"),
        },

        // S05：背景图层、渐变、滤镜与绘制原点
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
        | P::Filter => CapabilityStatus::Deferred {
            step: "S05",
            reason: "gradients, background image layers, and filter effects land in step S05",
            suggestion: None,
        },

        // S06：滚动吸附、滚动边距与滚动条着色
        P::ScrollSnapType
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
        | P::OverscrollBehaviorX
        | P::OverscrollBehaviorY
        | P::ScrollBehavior => CapabilityStatus::Deferred {
            step: "S06",
            reason: "scroll-snap, scroll padding/margin, and scrollbar styling land in step S06",
            suggestion: None,
        },

        // S07：合成隔离与高级动画控制
        P::Isolation
        | P::WillChange
        | P::Contain
        | P::TransitionBehavior
        | P::AnimationDirection
        | P::AnimationFillMode
        | P::AnimationPlayState
        | P::AnimationTimeline
        | P::AnimationRangeStart
        | P::AnimationRangeEnd
        | P::All => CapabilityStatus::Deferred {
            step: "S07",
            reason: "compositing hints and extended animation controls land in step S07",
            suggestion: None,
        },

        // 永久不支持项：超出桌面盒/弹性/网格渲染模型
        P::BackdropFilter => CapabilityStatus::Unsupported {
            reason: "`backdrop-filter` is outside ZenUI's single-pass software/GPU scene model",
            suggestion: "use a translucent `background-color` via `color-mix(in oklab, ...)`",
        },
        P::TextWrapStyle => CapabilityStatus::Unsupported {
            reason: "multi-line balancing (`text-wrap-style: balance/pretty`) is not supported",
            suggestion: "use `text-wrap: wrap` or `text-wrap: nowrap`",
        },
        P::MaskImage
        | P::MaskComposite
        | P::MaskMode
        | P::MaskType
        | P::MaskSize
        | P::MaskClip
        | P::MaskPosition
        | P::MaskRepeat
        | P::MaskOrigin
        | P::ClipPath => CapabilityStatus::Unsupported {
            reason: "arbitrary CSS masking and clip paths are not part of ZenUI's paint model",
            suggestion: "use `overflow: hidden` with `border-radius`",
        },
        P::Float | P::Clear => CapabilityStatus::Unsupported {
            reason: "CSS float layout is not supported in ZenUI's flex/grid engine",
            suggestion: "use `display: flex` or `display: grid`",
        },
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
        P::ListStylePosition | P::ListStyleType | P::ListStyleImage => {
            CapabilityStatus::Unsupported {
                reason: "HTML list marker formatting is not supported",
                suggestion: "render list markers explicitly inside a flex row",
            }
        }
        P::MixBlendMode | P::BackgroundBlendMode | P::BackgroundAttachment => {
            CapabilityStatus::Unsupported {
                reason: "arbitrary blend modes and fixed background attachments are not supported",
                suggestion: "use `opacity` or `color-mix()` for translucent layering",
            }
        }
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

/// 属性值级准入检查（如 `display: inline*`、`text-wrap: balance/pretty`、`border-style`、3D 变换）。
fn check_property_value(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    match prop {
        StandardProperty::Display => {
            if let CssValue::Ident(kw) = value {
                let lower = kw.to_ascii_lowercase();
                if matches!(lower.as_str(), "flex" | "grid" | "block" | "none") {
                    return Ok(());
                }
                return Err(CapabilityError::new(
                    format!("display: {kw}"),
                    CapabilityStatus::Unsupported {
                        reason: "ZenUI only supports `flex`, `grid`, `block`, and `none` display modes (no CSS inline formatting context)",
                        suggestion: "use `display: flex`, `display: grid`, `display: block`, or `display: none`",
                    },
                ));
            }
        }
        StandardProperty::TextWrap => {
            if let CssValue::Ident(kw) = value {
                let lower = kw.to_ascii_lowercase();
                if matches!(lower.as_str(), "balance" | "pretty") {
                    return Err(CapabilityError::new(
                        format!("text-wrap: {kw}"),
                        CapabilityStatus::Unsupported {
                            reason: "typographic line balancing (`balance`/`pretty`) is not supported",
                            suggestion: "use `text-wrap: wrap` or `text-wrap: nowrap`",
                        },
                    ));
                }
            }
        }
        StandardProperty::Position => {
            if let CssValue::Ident(kw) = value {
                let lower = kw.to_ascii_lowercase();
                if matches!(lower.as_str(), "fixed" | "sticky") {
                    return Err(CapabilityError::new(
                        format!("position: {kw}"),
                        CapabilityStatus::Deferred {
                            step: "S02",
                            reason: "`position: fixed` and `position: sticky` are planned for step S02",
                            suggestion: Some(
                                "use `position: absolute` inside an `overlay` or `relative` container in S01",
                            ),
                        },
                    ));
                }
            }
        }
        StandardProperty::BorderStyle
        | StandardProperty::BorderTopStyle
        | StandardProperty::BorderRightStyle
        | StandardProperty::BorderBottomStyle
        | StandardProperty::BorderLeftStyle
        | StandardProperty::BorderInlineStyle
        | StandardProperty::BorderBlockStyle
        | StandardProperty::BorderInlineStartStyle
        | StandardProperty::BorderInlineEndStyle
        | StandardProperty::BorderBlockStartStyle
        | StandardProperty::BorderBlockEndStyle => {
            if let CssValue::Ident(kw) = value {
                let lower = kw.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
                ) {
                    return Err(CapabilityError::new(
                        format!("{}: {kw}", prop.css_name()),
                        CapabilityStatus::Deferred {
                            step: "S05",
                            reason: "non-solid border strokes land in step S05",
                            suggestion: Some("use `solid` or `none` in S01"),
                        },
                    ));
                }
            }
        }
        StandardProperty::Transform => {
            check_no_3d_transform(value, raw_value)?;
        }
        _ => {}
    }
    Ok(())
}

fn check_no_3d_transform(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    match value {
        CssValue::Function { name, .. } => {
            let lower = name.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "matrix3d"
                    | "perspective"
                    | "rotate3d"
                    | "rotatex"
                    | "rotatey"
                    | "scale3d"
                    | "scalez"
                    | "translate3d"
                    | "translatez"
            ) {
                return Err(CapabilityError::new(
                    format!("transform: {raw_value}"),
                    CapabilityStatus::Unsupported {
                        reason: "3D transforms are outside ZenUI's 2D paint transform model",
                        suggestion: "use 2D `translate`, `scale`, and `rotate`",
                    },
                ));
            }
        }
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => {
            for item in items {
                check_no_3d_transform(item, raw_value)?;
            }
        }
        _ => {}
    }
    Ok(())
}

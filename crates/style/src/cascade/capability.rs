//! 声明式样式能力矩阵：统一定义当前渲染器准入边界、后续步骤项与永久拒绝项。
//!
//! 引擎核心本身使用完整 CSS 级联档位（[`CapabilityMatrix::FULL_CASCADE`]）以便对
//! Tailwind 4.3.5 与原始 CSS 语料做全量核对；生产作者面（`class`、`style="…"`、
//! `css!`）通过 [`CapabilityMatrix::CURRENT`] 在解析期统一把关：
//! 当前渲染器尚不能绘制/布局的属性、值、简写分量、伪类或伪元素都在这里返回结构化的
//! [`CapabilityError`]（含步骤编号与替代建议），绝不在布局或绘制期 `unimplemented!()`。

use std::fmt;

use zenui_css::at_rule::{ContainerFeature, MediaFeature};
use zenui_css::parser::{ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition};
use zenui_css::selector::{
    ComplexSelector, CompoundSelector, PseudoClass, PseudoElement, SelectorList, SimpleSelector,
};
use zenui_css::value::{CssValue, ListSeparator, Unit};

use super::property::{PropertyId, StandardProperty};

/// 单项能力在某档位下的准入状态。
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

    /// 查询伪元素的准入状态（与落地顺序 S03 伪元素盒及永久边界一致）。
    pub fn pseudo_element_status(self, pe: &PseudoElement) -> CapabilityStatus {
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
            PseudoElement::Other(_) => CapabilityStatus::Unsupported {
                reason: "only `::before`, `::after`, `::placeholder`, and `::selection` are in ZenUI's model",
                suggestion: "use an explicit child element or slot",
            },
        }
    }

    /// 校验单条声明（属性名 + 值级与简写分量约束）。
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
                    PseudoClass::PopoverOpen => {
                        return Err(CapabilityError::new(
                            ":popover-open",
                            CapabilityStatus::Unsupported {
                                reason: "HTML `:popover-open` is outside ZenUI's selector model",
                                suggestion: "use `data-[state=open]` on overlay/popover roots",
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
                conditions,
                ..
            } => {
                for cond in conditions {
                    check_rule_condition(cond)?;
                }
                self.check_selector_list(selector)?;
                for decl in declarations {
                    self.check_declaration(decl)?;
                }
                Ok(())
            }
            ParsedRule::Keyframes(kf) => Err(CapabilityError::new(
                format!("@keyframes {}", kf.name),
                CapabilityStatus::Deferred {
                    step: "S06",
                    reason: "custom `@keyframes` animations land in step S06",
                    suggestion: Some("use built-in `animate-spin` or `animate-pulse` in S01"),
                },
            )),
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

/// 标准属性在 S01 生产档位下的静态能力映射（严格对齐 `zenui-render` 实际绘制/布局与 ADR 0073–0079 路线图）。
const fn standard_property_status(prop: StandardProperty) -> CapabilityStatus {
    use StandardProperty as P;
    match prop {
        // S01 当前渲染器真实支持的属性（均匀圆角、均匀边框色/样式、逐边边框宽度、单阴影、2D 变换等）
        P::Direction
        | P::Container
        | P::ContainerType
        | P::ContainerName
        | P::PointerEvents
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
        | P::Color
        | P::TextDecoration
        | P::TextDecorationLine
        | P::WebkitLineClamp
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

        // S02：盒模型与布局词表补齐（margin、visibility、flex-basis、float/clear、order/place-*、字体族与配色方案）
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
        P::BorderTop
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
        | P::FontFeatureSettings
        | P::FontVariationSettings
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
        | P::AccentColor
        | P::ForcedColorAdjust => CapabilityStatus::Deferred {
            step: "S03",
            reason: "extended typography, forced-colors painting, and text-input styling land in step S03",
            suggestion: None,
        },

        // S04：绘制组、层叠上下文与 clip-path
        P::Isolation | P::ClipPath => CapabilityStatus::Deferred {
            step: "S04",
            reason: "paint groups, stacking isolation, and `clip-path` land in step S04",
            suggestion: Some("use `overflow: hidden` with `border-radius` in S01"),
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
        P::BackdropFilter => CapabilityStatus::Deferred {
            step: "S09",
            reason: "`backdrop-filter` requires vello backdrop support scheduled for step S09",
            suggestion: Some("use a translucent `background-color` via `color-mix(in oklab, ...)`"),
        },
        P::MaskImage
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
        P::ListStylePosition | P::ListStyleType | P::ListStyleImage => {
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

/// 属性值级与简写分量准入检查。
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
                if lower == "flow-root" {
                    return Err(CapabilityError::new(
                        "display: flow-root",
                        CapabilityStatus::Deferred {
                            step: "S02",
                            reason: "`display: flow-root` lands in step S02",
                            suggestion: Some("use `display: block` or `display: flex` in S01"),
                        },
                    ));
                }
                return Err(CapabilityError::new(
                    format!("display: {kw}"),
                    CapabilityStatus::Unsupported {
                        reason: "ZenUI does not implement CSS inline/table formatting contexts",
                        suggestion: "use `display: flex` (e.g. `flex w-fit`), `display: grid`, `display: block`, or `display: none`",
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
                        CapabilityStatus::Deferred {
                            step: "S08",
                            reason: "typographic line balancing (`balance`/`pretty`) lands in step S08",
                            suggestion: Some(
                                "use `text-wrap: wrap` or `text-wrap: nowrap` until S08",
                            ),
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
        StandardProperty::Background => {
            check_background_shorthand(value, raw_value)?;
        }
        StandardProperty::Border
        | StandardProperty::BorderStyle
        | StandardProperty::Outline
        | StandardProperty::OutlineStyle => {
            check_stroke_style_tokens(prop.css_name(), value)?;
        }
        StandardProperty::BoxShadow => {
            if matches!(
                value,
                CssValue::List {
                    separator: ListSeparator::Comma,
                    items,
                } if items.len() > 1
            ) {
                return Err(CapabilityError::new(
                    format!("box-shadow: {raw_value}"),
                    CapabilityStatus::Deferred {
                        step: "S03",
                        reason: "multi-layer shadow lists land in step S03 (S01 supports a single shadow)",
                        suggestion: Some("use a single `box-shadow` value in S01"),
                    },
                ));
            }
        }
        StandardProperty::TextDecoration | StandardProperty::TextDecorationLine => {
            check_s01_text_decoration(prop.css_name(), value)?;
        }
        StandardProperty::TransitionProperty => {
            check_s01_transition_property(value, raw_value)?;
        }
        StandardProperty::Transition => {
            check_s01_transition_shorthand(value, raw_value)?;
        }
        StandardProperty::Animation => {
            check_s01_animation(value, raw_value)?;
        }
        StandardProperty::Transform => {
            check_s01_transform(value, raw_value)?;
        }
        StandardProperty::Translate => {
            if matches!(
                value,
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } if items.len() >= 3
            ) {
                return Err(CapabilityError::new(
                    format!("translate: {raw_value}"),
                    CapabilityStatus::Unsupported {
                        reason: "3D `translate` (Z axis) is outside ZenUI's 2D paint transform model",
                        suggestion: "use 2D `translate: <x> <y>`",
                    },
                ));
            }
        }
        StandardProperty::Scale => {
            if matches!(
                value,
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } if items.len() >= 3
            ) {
                return Err(CapabilityError::new(
                    format!("scale: {raw_value}"),
                    CapabilityStatus::Unsupported {
                        reason: "3D `scale` (Z axis) is outside ZenUI's 2D paint transform model",
                        suggestion: "use 2D `scale: <x> <y>`",
                    },
                ));
            }
        }
        StandardProperty::Rotate => {
            if let CssValue::List {
                separator: ListSeparator::Space,
                items,
            } = value
                && items.len() >= 2
            {
                return Err(CapabilityError::new(
                    format!("rotate: {raw_value}"),
                    CapabilityStatus::Unsupported {
                        reason: "3D axis `rotate` is outside ZenUI's 2D paint transform model",
                        suggestion: "use a single 2D angle such as `rotate: 45deg`",
                    },
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_background_shorthand(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    match value {
        CssValue::Function { name, .. } => {
            let lower = name.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "linear-gradient"
                    | "radial-gradient"
                    | "conic-gradient"
                    | "repeating-linear-gradient"
                    | "repeating-radial-gradient"
                    | "repeating-conic-gradient"
                    | "url"
                    | "image-set"
            ) {
                return Err(CapabilityError::new(
                    format!("background: {raw_value}"),
                    CapabilityStatus::Deferred {
                        step: "S03",
                        reason: "gradients and background image layers land in step S03",
                        suggestion: Some("use a solid or `color-mix()` `background-color` in S01"),
                    },
                ));
            }
        }
        CssValue::List { items, .. } => {
            for item in items {
                check_background_shorthand(item, raw_value)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_stroke_style_tokens(prop_name: &str, value: &CssValue) -> Result<(), CapabilityError> {
    match value {
        CssValue::Ident(kw) => {
            let lower = kw.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
            ) {
                return Err(CapabilityError::new(
                    format!("{prop_name}: {kw}"),
                    CapabilityStatus::Deferred {
                        step: "S03",
                        reason: "non-solid border and outline strokes land in step S03",
                        suggestion: Some("use `solid` or `none` in S01"),
                    },
                ));
            }
        }
        CssValue::List { items, .. } => {
            for item in items {
                check_stroke_style_tokens(prop_name, item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_s01_text_decoration(prop_name: &str, value: &CssValue) -> Result<(), CapabilityError> {
    match value {
        CssValue::Ident(kw) => {
            let lower = kw.to_ascii_lowercase();
            if matches!(lower.as_str(), "overline" | "blink") {
                return Err(CapabilityError::new(
                    format!("{prop_name}: {kw}"),
                    CapabilityStatus::Deferred {
                        step: "S03",
                        reason: "`overline` and `blink` text decorations land in step S03 (S01 supports `none`, `underline`, and `line-through`)",
                        suggestion: Some("use `underline`, `line-through`, or `none` in S01"),
                    },
                ));
            }
        }
        CssValue::List { items, .. } => {
            for item in items {
                check_s01_text_decoration(prop_name, item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// 判断单个属性名是否属于 S01 `interpolate_paint` 可处理的 paint 过渡目标。
fn is_s01_paint_transition_target(name: &str) -> bool {
    if name.starts_with("--") {
        return true;
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        "none"
            | "color"
            | "background-color"
            | "border-color"
            | "outline-color"
            | "text-decoration-color"
            | "fill"
            | "stroke"
            | "opacity"
            | "border-radius"
            | "box-shadow"
            | "transform"
            | "translate"
            | "scale"
            | "rotate"
    )
}

fn check_s01_transition_property(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    match value {
        CssValue::Wide(_) => Ok(()),
        CssValue::Ident(kw) if is_s01_paint_transition_target(kw) => Ok(()),
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => {
            for item in items {
                check_s01_transition_property(item, raw_value)?;
            }
            Ok(())
        }
        _ => Err(CapabilityError::new(
            format!("transition-property: {raw_value}"),
            CapabilityStatus::Deferred {
                step: "S06",
                reason: "layout, discrete, and extended property transitions land in step S06 (S01 interpolates paint colors, opacity, radius, shadow, and 2D transform)",
                suggestion: Some(
                    "use `transition-colors`, `transition-opacity`, `transition-shadow`, `transition-transform`, or `transition-none` in S01",
                ),
            },
        )),
    }
}

fn check_s01_transition_shorthand(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(value, CssValue::Wide(_)) {
        return Ok(());
    }
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items,
        other => std::slice::from_ref(other),
    };
    for layer in layers {
        let items: &[CssValue] = match layer {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => items,
            other => std::slice::from_ref(other),
        };
        let mut time_count = 0usize;
        for item in items {
            match item {
                CssValue::Dimension {
                    unit: Unit::S | Unit::Ms,
                    ..
                } => {
                    time_count += 1;
                    if time_count >= 2 {
                        return Err(CapabilityError::new(
                            format!("transition: {raw_value}"),
                            CapabilityStatus::Deferred {
                                step: "S06",
                                reason: "`transition-delay` scheduling lands with extended transitions in step S06",
                                suggestion: Some("omit the delay term in S01"),
                            },
                        ));
                    }
                }
                CssValue::Ident(kw) => {
                    let lower = kw.to_ascii_lowercase();
                    if lower == "allow-discrete" {
                        return Err(CapabilityError::new(
                            format!("transition: {raw_value}"),
                            CapabilityStatus::Deferred {
                                step: "S06",
                                reason: "discrete transitions (`allow-discrete`) land in step S06",
                                suggestion: None,
                            },
                        ));
                    }
                    if matches!(
                        lower.as_str(),
                        "ease"
                            | "linear"
                            | "ease-in"
                            | "ease-out"
                            | "ease-in-out"
                            | "step-start"
                            | "step-end"
                            | "normal"
                    ) {
                        continue;
                    }
                    if !is_s01_paint_transition_target(kw) {
                        return Err(CapabilityError::new(
                            format!("transition: {raw_value}"),
                            CapabilityStatus::Deferred {
                                step: "S06",
                                reason: "layout, discrete, and extended property transitions land in step S06 (S01 interpolates paint colors, opacity, radius, shadow, and 2D transform)",
                                suggestion: Some(
                                    "transition paint properties (`color`, `background-color`, `opacity`, `transform`, etc.) in S01",
                                ),
                            },
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn check_s01_animation(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    match value {
        CssValue::Wide(_) => Ok(()),
        CssValue::Ident(kw) if kw.eq_ignore_ascii_case("none") => Ok(()),
        CssValue::Var { name, .. } if name == "--animate-spin" || name == "--animate-pulse" => {
            Ok(())
        }
        _ => Err(CapabilityError::new(
            format!("animation: {raw_value}"),
            CapabilityStatus::Deferred {
                step: "S06",
                reason: "arbitrary CSS `@keyframes` animations land in step S06 (S01 supports `none`, `animate-spin`, and `animate-pulse`)",
                suggestion: Some(
                    "use `animation: none`, `animate-spin`, or `animate-pulse` in S01",
                ),
            },
        )),
    }
}

fn check_s01_transform(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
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
            if matches!(lower.as_str(), "skew" | "skewx" | "skewy" | "matrix") {
                return Err(CapabilityError::new(
                    format!("transform: {raw_value}"),
                    CapabilityStatus::Deferred {
                        step: "S03",
                        reason: "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                        suggestion: Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                    },
                ));
            }
        }
        CssValue::List { items, .. } => {
            for item in items {
                check_s01_transform(item, raw_value)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_rule_condition(cond: &RuleCondition) -> Result<(), CapabilityError> {
    match cond {
        RuleCondition::StartingStyle => Err(CapabilityError::new(
            "@starting-style",
            CapabilityStatus::Deferred {
                step: "S06",
                reason: "`@starting-style` entry transitions land in step S06",
                suggestion: None,
            },
        )),
        RuleCondition::Media(list) => {
            for query in &list.queries {
                for feat in &query.features {
                    match feat {
                        MediaFeature::Width { value, .. } | MediaFeature::Height { value, .. } => {
                            if !is_query_length_value(value) {
                                return Err(CapabilityError::new(
                                    "@media",
                                    CapabilityStatus::Unsupported {
                                        reason: "`@media` width/height conditions require a CSS length",
                                        suggestion: "use a length such as `48rem`, `640px`, or `calc(...)`",
                                    },
                                ));
                            }
                        }
                        MediaFeature::Other { name, .. } => {
                            return Err(CapabilityError::new(
                                format!("@media ({name})"),
                                CapabilityStatus::Unsupported {
                                    reason: "unsupported `@media` feature in ZenUI",
                                    suggestion: "use supported width/height, color-scheme, reduced-motion, contrast, forced-colors, orientation, or pointer queries",
                                },
                            ));
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        }
        RuleCondition::Container(cq) => {
            for feat in &cq.features {
                match feat {
                    ContainerFeature::InlineSize { value, .. }
                    | ContainerFeature::BlockSize { value, .. } => {
                        if !is_query_length_value(value) {
                            return Err(CapabilityError::new(
                                "@container",
                                CapabilityStatus::Unsupported {
                                    reason: "`@container` size conditions require a CSS length",
                                    suggestion: "use a length such as `30rem`, `480px`, or `calc(...)`",
                                },
                            ));
                        }
                    }
                    ContainerFeature::Other(name) => {
                        return Err(CapabilityError::new(
                            format!("@container {name}(…)"),
                            CapabilityStatus::Unsupported {
                                reason: "unsupported `@container` query function in ZenUI",
                                suggestion: "use inline-size or block-size range conditions",
                            },
                        ));
                    }
                }
            }
            Ok(())
        }
        RuleCondition::Supports(_) => Ok(()),
    }
}

fn is_query_length_value(val: &CssValue) -> bool {
    match val {
        CssValue::Dimension { unit, .. } => {
            matches!(
                unit,
                Unit::Px
                    | Unit::Pt
                    | Unit::Rem
                    | Unit::Em
                    | Unit::Vw
                    | Unit::Vh
                    | Unit::Dvw
                    | Unit::Dvh
                    | Unit::Svw
                    | Unit::Svh
                    | Unit::Lvw
                    | Unit::Lvh
                    | Unit::Ch
                    | Unit::Ex
                    | Unit::Cap
                    | Unit::Ic
                    | Unit::Lh
                    | Unit::Rlh
                    | Unit::Cqw
                    | Unit::Cqh
                    | Unit::Cqi
                    | Unit::Cqb
                    | Unit::Cqmin
                    | Unit::Cqmax
            ) || matches!(
                unit,
                Unit::Other(u)
                    if matches!(
                        u.as_str(),
                        "cm" | "mm"
                            | "q"
                            | "in"
                            | "pc"
                            | "vmin"
                            | "vmax"
                            | "svmin"
                            | "svmax"
                            | "lvmin"
                            | "lvmax"
                            | "dvmin"
                            | "dvmax"
                            | "vi"
                            | "vb"
                    )
            )
        }
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) | CssValue::Var { .. } => true,
        _ => false,
    }
}

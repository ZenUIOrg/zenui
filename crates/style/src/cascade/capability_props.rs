//! 标准属性在 S01 生产档位（`CURRENT`）与完整级联档位（`FULL_CASCADE`）下的能力映射与值校验。
//!
//! 拆离自 `capability.rs` 以控制单文件体积；`FULL_CASCADE` 的属性准入与单声明校验直接复用
//! [`StandardProperty::is_rejected_in_full_cascade`] 与 [`super::decl_validate::is_valid_full_cascade_decl`]，
//! 与 `@supports` 和预级联过滤保持同一事实源。

#[cfg(feature = "runtime-css")]
use zenui_css_ir::at_rule::{MAX_KEYFRAME_DECLS_PER_RULE, MAX_PARSED_RULES_PER_SHEET};
#[cfg(feature = "runtime-css")]
use zenui_css_ir::parser::{ParsedRule, ParsedSheet};
#[cfg(feature = "runtime-css")]
use zenui_css_ir::value::CssValue;

#[cfg(feature = "runtime-css")]
use super::capability::CapabilityError;
use super::capability::CapabilityStatus;
#[cfg(feature = "runtime-css")]
use super::decl_validate::is_valid_full_cascade_decl;
#[cfg(feature = "runtime-css")]
use super::deps::StagedRelationCompounds;
use super::property::StandardProperty;
#[cfg(feature = "runtime-css")]
use super::property::{MAX_INTERNED_NAME_BYTES, PropertyId};
#[cfg(feature = "runtime-css")]
use super::value::{MAX_INTERNED_VALUE_BYTES, check_decl_deterministic_intern_limits};

/// 标准属性在 `FULL_CASCADE` 档位下的静态准入状态。
pub(crate) const fn full_cascade_property_status(prop: StandardProperty) -> CapabilityStatus {
    if prop.is_rejected_in_full_cascade() {
        return CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!(
                "legacy vendor-prefixed property is not supported in full cascade"
            ),
            suggestion: crate::cascade::capability::cap_hint!(
                "use the standard unprefixed CSS property instead"
            ),
        };
    }
    CapabilityStatus::Supported
}

/// 在 `FULL_CASCADE` 档位下校验单条声明的属性存在性、遗留前缀拒绝与值文法（与 `@supports` 及预级联同源）。
#[cfg(feature = "runtime-css")]
pub(crate) fn check_full_cascade_property_and_value(
    property: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if PropertyId::is_valid_custom_name(property) {
        super::value::check_decl_deterministic_intern_limits(property, None, value, raw_value)
            .map_err(|reason| {
                CapabilityError::new(
                    property,
                    CapabilityStatus::Unsupported {
                        reason,
                        suggestion: crate::cascade::capability::cap_hint!(
                            "shorten the custom property name or value within ZenUI's size limits"
                        ),
                    },
                )
            })?;
        zenui_css_value_parse::value::validate_declaration_value_str(raw_value, false, true)
            .map_err(|_| {
                CapabilityError::new(
                    property,
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "malformed `var()` or `attr()` inside custom property value"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "ensure every nested `var()` and `attr()` has valid syntax"
                        ),
                    },
                )
            })?;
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
                reason: crate::cascade::capability::cap_reason!("unknown CSS property"),
                suggestion: crate::cascade::capability::cap_hint!(
                    "check the property spelling or use a `--custom` property"
                ),
            },
        ));
    };
    let status = full_cascade_property_status(std_prop);
    if !status.is_supported() {
        return Err(CapabilityError::new(property, status));
    }
    if !is_valid_full_cascade_decl(std_prop, value, Some(raw_value)) {
        let prop_diag = super::property_syntax::truncate_diag_text(property, 128);
        let val_diag = super::property_syntax::truncate_diag_text(raw_value, 128);
        return Err(CapabilityError::new(
            format!("{prop_diag}: {val_diag}"),
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "invalid CSS value for property in full cascade"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "check the CSS value grammar for this property"
                ),
            },
        ));
    }
    check_decl_deterministic_intern_limits(property, Some(std_prop), value, raw_value).map_err(
        |reason| {
            CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason,
                    suggestion: crate::cascade::capability::cap_hint!(
                        "shorten the declaration value within ZenUI's size limits"
                    ),
                },
            )
        },
    )
}

#[cfg(feature = "runtime-css")]
fn check_full_cascade_surviving_decl(
    property: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<bool, CapabilityError> {
    if PropertyId::is_valid_custom_name(property) {
        if zenui_css_value_parse::value::validate_declaration_value_str(raw_value, false, true)
            .is_err()
        {
            return Ok(false);
        }
        check_decl_deterministic_intern_limits(property, None, value, raw_value).map_err(
            |reason| {
                CapabilityError::new(
                    property,
                    CapabilityStatus::Unsupported {
                        reason,
                        suggestion: crate::cascade::capability::cap_hint!(
                            "shorten the custom property name or value within ZenUI's size limits"
                        ),
                    },
                )
            },
        )?;
        return Ok(true);
    }
    let lower = if property.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(property.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(property)
    };
    let Some(std_prop) = StandardProperty::from_css_name(lower.as_ref()) else {
        return Ok(false);
    };
    if !is_valid_full_cascade_decl(std_prop, value, Some(raw_value)) {
        return Ok(false);
    }
    check_decl_deterministic_intern_limits(property, Some(std_prop), value, raw_value).map_err(
        |reason| {
            CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason,
                    suggestion: crate::cascade::capability::cap_hint!(
                        "shorten the declaration value within ZenUI's size limits"
                    ),
                },
            )
        },
    )?;
    Ok(true)
}

/// 在 `FULL_CASCADE` 档位下零副作用校验整张样式表的确定性资源预算（属性名/值/编码键长度、
/// `@property` 上限及关键帧声明总数），同时保持未知属性与无效静态字面量的规范容错语义。
#[cfg(feature = "runtime-css")]
pub(crate) fn check_full_cascade_sheet_resource_limits(
    sheet: &ParsedSheet,
    check_relation_capacity: bool,
) -> Result<(), CapabilityError> {
    let mut style_rules = 0usize;
    let mut prop_rules = 0usize;
    let mut kf_rules = 0usize;
    let mut staged_relations = StagedRelationCompounds::default();
    for rule in &sheet.rules {
        match rule {
            ParsedRule::Style {
                selector,
                declarations,
                conditions,
                ..
            } => {
                let mut surviving = 0usize;
                for decl in declarations {
                    if check_full_cascade_surviving_decl(
                        &decl.property,
                        &decl.value,
                        &decl.raw_value,
                    )? {
                        surviving += 1;
                    }
                }
                if surviving > 0 {
                    style_rules += 1;
                    if style_rules > MAX_PARSED_RULES_PER_SHEET {
                        return Err(CapabilityError::new(
                            "stylesheet",
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "stylesheet exceeds maximum rule count"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "split the stylesheet into smaller sheets within the rule budget"
                                ),
                            },
                        ));
                    }
                    if check_relation_capacity {
                        staged_relations
                            .stage_rule(selector, conditions, false)
                            .map_err(|_| {
                                CapabilityError::new(
                                    "stylesheet",
                                    CapabilityStatus::Unsupported {
                                        reason: crate::cascade::capability::cap_reason!("stylesheet exceeds maximum unique relation compound count (4096)"),
                                        suggestion: crate::cascade::capability::cap_hint!("reduce the number of distinct relation selector compounds in the stylesheet"),
                                    },
                                )
                            })?;
                    }
                }
            }
            ParsedRule::Property { rule, .. } => {
                if rule.name.len() > MAX_INTERNED_NAME_BYTES {
                    return Err(CapabilityError::new(
                        rule.name.as_str(),
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "custom property name exceeds maximum byte length (1024 bytes)"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "shorten the `@property` name within ZenUI's size limits"
                            ),
                        },
                    ));
                }
                if rule
                    .initial_value
                    .as_deref()
                    .is_some_and(|v| v.len() > MAX_INTERNED_VALUE_BYTES)
                {
                    return Err(CapabilityError::new(
                        rule.name.as_str(),
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "`@property` `initial-value` exceeds maximum byte length (65536 bytes)"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "shorten the `initial-value` within ZenUI's size limits"
                            ),
                        },
                    ));
                }
                if super::property_syntax::is_valid_full_cascade_property_rule(rule) {
                    prop_rules += 1;
                    if prop_rules > MAX_PARSED_RULES_PER_SHEET {
                        return Err(CapabilityError::new(
                            "@property",
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "stylesheet exceeds maximum `@property` count"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "reduce the number of `@property` rules within the sheet budget"
                                ),
                            },
                        ));
                    }
                }
            }
            ParsedRule::Keyframes { rule, .. } => {
                let mut total_kf_decls = 0usize;
                for stop in &rule.stops {
                    for (property, raw_value, value) in &stop.declarations {
                        if check_full_cascade_surviving_decl(property, value, raw_value)? {
                            total_kf_decls += 1;
                            if total_kf_decls > MAX_KEYFRAME_DECLS_PER_RULE {
                                return Err(CapabilityError::new(
                                    "@keyframes",
                                    CapabilityStatus::Unsupported {
                                        reason: crate::cascade::capability::cap_reason!(
                                            "`@keyframes` exceeds maximum total declaration count"
                                        ),
                                        suggestion: crate::cascade::capability::cap_hint!(
                                            "reduce the number of declarations in this `@keyframes` rule"
                                        ),
                                    },
                                ));
                            }
                        }
                    }
                }
                kf_rules += 1;
                if kf_rules > MAX_PARSED_RULES_PER_SHEET {
                    return Err(CapabilityError::new(
                        "@keyframes",
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "stylesheet exceeds maximum `@keyframes` count"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "reduce the number of `@keyframes` rules within the sheet budget"
                            ),
                        },
                    ));
                }
            }
        }
    }
    Ok(())
}

/// 标准属性在 S01 生产档位下的静态能力映射（严格对齐 S01 引擎核心与 ADR 0073–0079 路线图）。
pub(crate) const fn standard_property_status(prop: StandardProperty) -> CapabilityStatus {
    use StandardProperty as P;
    match prop {
        // S01–S02 引擎核心支持的属性（含 S02 盒模型、margin、box-sizing、逐节点 direction/color-scheme、
        // visibility、flex-basis、float/clear、order/place-*、逻辑尺寸/溢出、grid-template-areas/grid、font-family）
        P::Container
        | P::ContainerType
        | P::ContainerName
        | P::Direction
        | P::BoxSizing
        | P::FontFamily
        | P::ColorScheme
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
        | P::Margin
        | P::MarginInline
        | P::MarginBlock
        | P::MarginInlineStart
        | P::MarginInlineEnd
        | P::MarginBlockStart
        | P::MarginBlockEnd
        | P::MarginTop
        | P::MarginRight
        | P::MarginBottom
        | P::MarginLeft
        | P::ZIndex
        | P::Order
        | P::Float
        | P::Clear
        | P::Grid
        | P::GridTemplate
        | P::GridTemplateAreas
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
        | P::InlineSize
        | P::BlockSize
        | P::MinInlineSize
        | P::MaxInlineSize
        | P::MinBlockSize
        | P::MaxBlockSize
        | P::Flex
        | P::FlexBasis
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
        | P::PlaceContent
        | P::PlaceItems
        | P::PlaceSelf
        | P::AlignContent
        | P::AlignItems
        | P::JustifyContent
        | P::JustifyItems
        | P::Gap
        | P::ColumnGap
        | P::RowGap
        | P::AlignSelf
        | P::JustifySelf
        | P::Overflow
        | P::OverflowInline
        | P::OverflowBlock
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
        | P::TransitionTimingFunction
        // S03：逐角/椭圆圆角、逐边边框颜色/样式/简写、渐变与多层背景、2D 变换原点/参考盒、伪元素内容与绘制排版扩展
        | P::BorderStartStartRadius
        | P::BorderStartEndRadius
        | P::BorderEndEndRadius
        | P::BorderEndStartRadius
        | P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius
        | P::CornerShape
        | P::CornerStartStartShape
        | P::CornerStartEndShape
        | P::CornerEndEndShape
        | P::CornerEndStartShape
        | P::CornerTopLeftShape
        | P::CornerTopRightShape
        | P::CornerBottomRightShape
        | P::CornerBottomLeftShape
        | P::BorderInline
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
        | P::BorderLeftStyle
        | P::Content
        | P::BackgroundImage
        | P::BackgroundSize
        | P::BackgroundClip
        | P::BackgroundPosition
        | P::BackgroundPositionX
        | P::BackgroundPositionY
        | P::BackgroundRepeat
        | P::BackgroundOrigin
        | P::TransformOrigin
        | P::TransformBox
        | P::Fill
        | P::Stroke
        | P::ImageRendering
        | P::FontStyle
        | P::FontStretch
        | P::FontVariantNumeric
        | P::TextShadow
        | P::TextDecorationColor
        | P::TextDecorationStyle
        | P::TextDecorationThickness
        | P::TextUnderlineOffset
        | P::WebkitLineClamp
        | P::WebkitBoxOrient
        | P::CaretColor
        | P::AccentColor
        | P::ForcedColorAdjust
        // S04：绘制组、层叠上下文、clip-path 与逐节点命中/选中交互
        | P::Isolation
        | P::ClipPath
        | P::PointerEvents
        | P::UserSelect
        | P::WebkitUserSelect
        // S05：滤镜与混合模式
        | P::Filter
        | P::MixBlendMode
        | P::BackgroundBlendMode
        // S06：计算值动效与 `@keyframes`
        | P::TransitionBehavior
        | P::TransitionDelay
        | P::AnimationName
        | P::AnimationDuration
        | P::AnimationTimingFunction
        | P::AnimationDelay
        | P::AnimationIterationCount
        | P::AnimationDirection
        | P::AnimationFillMode
        | P::AnimationPlayState
        // S08：文本引擎扩展（统一最优断行、连字符、空白折叠、制表位、字形特性与字体微调）
        | P::TextWrapStyle
        | P::TextIndent
        | P::WordSpacing
        | P::Font
        | P::FontFeatureSettings
        | P::FontVariationSettings
        | P::FontVariantCaps
        | P::TextTransform
        | P::Hyphens
        | P::WhiteSpaceCollapse
        | P::TabSize
        | P::WebkitFontSmoothing
        // S09：遮罩与背景滤镜
        | P::BackdropFilter
        | P::Mask
        | P::MaskImage
        | P::MaskComposite
        | P::MaskMode
        | P::MaskSize
        | P::MaskClip
        | P::MaskPosition
        | P::MaskRepeat
        | P::MaskOrigin => CapabilityStatus::Supported,

        P::Perspective | P::PerspectiveOrigin | P::TransformStyle | P::BackfaceVisibility => {
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!("3D transforms and perspective are outside ZenUI's 2D desktop rendering model"),
                suggestion: crate::cascade::capability::cap_hint!("use 2D transforms (`translate`, `scale`, `rotate`, `skew`, `matrix`) instead"),
            }
        }

        // 滚动吸附、滚动边距、滚动条配色/槽位、过滚链与平滑滚动扩展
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
        | P::OverscrollBehaviorInline
        | P::OverscrollBehaviorBlock
        | P::OverscrollBehaviorX
        | P::OverscrollBehaviorY
        | P::ScrollBehavior
        // 合成提示、隔离与全属性重置简写
        | P::WillChange
        | P::Contain
        | P::All => CapabilityStatus::Supported,

        // 遗留非标准浏览器前缀属性（与 `is_rejected_in_full_cascade()` 同源，保持 `CURRENT ⊆ FULL_CASCADE`）
        P::WebkitHyphens => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("legacy `-webkit-hyphens` prefix is unsupported; ZenUI implements standard `hyphens`"),
            suggestion: crate::cascade::capability::cap_hint!("use standard `hyphens` (`none`, `manual`, `auto`) instead"),
        },
        P::MozOsxFontSmoothing => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("legacy `-moz-osx-font-smoothing` prefix is unsupported; ZenUI implements `-webkit-font-smoothing`"),
            suggestion: crate::cascade::capability::cap_hint!("use `-webkit-font-smoothing` (`auto`, `antialiased`, `subpixel-antialiased`, `none`) instead"),
        },
        P::WebkitBackdropFilter => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("legacy `-webkit-backdrop-filter` prefix is unsupported; ZenUI implements standard `backdrop-filter`"),
            suggestion: crate::cascade::capability::cap_hint!("use standard `backdrop-filter` instead"),
        },
        P::MaskType => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("SVG `<mask>` element `mask-type` is outside ZenUI's 2D CSS mask model"),
            suggestion: crate::cascade::capability::cap_hint!("use `mask-mode: alpha` or `mask-mode: luminance` instead"),
        },

        // 永久不支持项：超出桌面盒/弹性/网格渲染模型
        P::TableLayout | P::CaptionSide | P::BorderCollapse | P::BorderSpacing => {
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!("CSS table formatting contexts are not supported"),
                suggestion: crate::cascade::capability::cap_hint!("use `display: grid` for tabular layouts"),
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
        | P::BoxDecorationBreak
        | P::WebkitBoxDecorationBreak => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("CSS multi-column fragmentation is not supported"),
            suggestion: crate::cascade::capability::cap_hint!("use `display: grid` with explicit columns"),
        },
        P::ListStyle | P::ListStylePosition | P::ListStyleType | P::ListStyleImage => {
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!("HTML list marker formatting is not supported"),
                suggestion: crate::cascade::capability::cap_hint!("render list markers explicitly inside a flex row"),
            }
        }
        P::BackgroundAttachment => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("fixed/local background attachment scrolling is not supported"),
            suggestion: crate::cascade::capability::cap_hint!("position a dedicated background layer explicitly"),
        },
        P::Appearance
        | P::Resize
        | P::TouchAction
        | P::VerticalAlign
        | P::Zoom
        | P::FieldSizing => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("browser-specific form/inline formatting controls do not apply in ZenUI"),
            suggestion: crate::cascade::capability::cap_hint!("use flex/grid alignment (`align-items`, `justify-content`) and explicit sizing"),
        },
        P::AnimationTimeline
        | P::AnimationRange
        | P::AnimationRangeStart
        | P::AnimationRangeEnd => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("scroll-driven animation timelines are outside ZenUI's desktop animation model"),
            suggestion: crate::cascade::capability::cap_hint!("drive scroll-linked updates from explicit scroll callbacks or standard S06 animations"),
        },
        P::InterpolateSize => CapabilityStatus::Unsupported {
            reason: crate::cascade::capability::cap_reason!("`interpolate-size` intrinsic keyword sizing transitions are outside ZenUI's desktop model"),
            suggestion: crate::cascade::capability::cap_hint!("animate explicit numeric dimensions or transforms instead"),
        },
    }
}

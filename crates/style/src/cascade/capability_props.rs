//! 标准属性在 S01 生产档位（`CURRENT`）与完整级联档位（`FULL_CASCADE`）下的能力映射与值校验。
//!
//! 拆离自 `capability.rs` 以控制单文件体积；`FULL_CASCADE` 的属性准入与单声明校验直接复用
//! [`StandardProperty::is_rejected_in_full_cascade`] 与 [`super::decl_validate::is_valid_full_cascade_decl`]，
//! 与 `@supports` 和预级联过滤保持同一事实源。

use zenui_css::value::CssValue;

use super::capability::{CapabilityError, CapabilityStatus};
use super::decl_validate::is_valid_full_cascade_decl;
use super::property::{PropertyId, StandardProperty};

/// 标准属性在 `FULL_CASCADE` 档位下的静态准入状态。
pub(crate) const fn full_cascade_property_status(prop: StandardProperty) -> CapabilityStatus {
    if prop.is_rejected_in_full_cascade() {
        return CapabilityStatus::Unsupported {
            reason: "legacy vendor-prefixed property is not supported in full cascade",
            suggestion: "use the standard unprefixed CSS property instead",
        };
    }
    CapabilityStatus::Supported
}

/// 在 `FULL_CASCADE` 档位下校验单条声明的属性存在性、遗留前缀拒绝与值文法（与 `@supports` 及预级联同源）。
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
                        suggestion: "shorten the custom property name or value within ZenUI's size limits",
                    },
                )
            })?;
        zenui_css::value::validate_declaration_value_str(raw_value, false, true).map_err(|_| {
            CapabilityError::new(
                property,
                CapabilityStatus::Unsupported {
                    reason: "malformed `var()` or `attr()` inside custom property value",
                    suggestion: "ensure every nested `var()` and `attr()` has valid syntax",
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
                reason: "unknown CSS property",
                suggestion: "check the property spelling or use a `--custom` property",
            },
        ));
    };
    let status = full_cascade_property_status(std_prop);
    if !status.is_supported() {
        return Err(CapabilityError::new(property, status));
    }
    if !is_valid_full_cascade_decl(std_prop, value, Some(raw_value)) {
        return Err(CapabilityError::new(
            format!("{property}: {raw_value}"),
            CapabilityStatus::Unsupported {
                reason: "invalid CSS value for property in full cascade",
                suggestion: "check the CSS value grammar for this property",
            },
        ));
    }
    super::value::check_decl_deterministic_intern_limits(property, Some(std_prop), value, raw_value)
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

/// 标准属性在 S01 生产档位下的静态能力映射（严格对齐 S01 引擎核心与 ADR 0073–0079 路线图）。
pub(crate) const fn standard_property_status(prop: StandardProperty) -> CapabilityStatus {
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
        | P::TransformBox
        | P::Fill
        | P::Stroke
        | P::ImageRendering => CapabilityStatus::Deferred {
            step: "S03",
            reason: "gradients, background image layers, and paint primitives land in step S03",
            suggestion: None,
        },
        P::Perspective | P::PerspectiveOrigin | P::TransformStyle | P::BackfaceVisibility => {
            CapabilityStatus::Unsupported {
                reason: "3D transforms and perspective are outside ZenUI's 2D desktop rendering model",
                suggestion: "use 2D transforms (`translate`, `scale`, `rotate`, `skew`) instead",
            }
        }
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
        | P::BoxDecorationBreak
        | P::WebkitBoxDecorationBreak => CapabilityStatus::Unsupported {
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
        P::AnimationTimeline
        | P::AnimationRange
        | P::AnimationRangeStart
        | P::AnimationRangeEnd => CapabilityStatus::Unsupported {
            reason: "scroll-driven animation timelines are outside ZenUI's desktop animation model",
            suggestion: "drive scroll-linked updates from explicit scroll callbacks or standard S06 animations",
        },
        P::InterpolateSize => CapabilityStatus::Unsupported {
            reason: "`interpolate-size` intrinsic keyword sizing transitions are outside ZenUI's desktop model",
            suggestion: "animate explicit numeric dimensions or transforms instead",
        },
    }
}

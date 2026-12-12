//! 旧类型化 [`InlineDecl::new`]（[`Property`] + [`StyleValue`]）到统一 CSS 级联 [`Decl`] 的无损降级。
//!
//! 遵循 ADR-0073：inline 类型化声明与原始 CSS 声明共享同一规则模型，按出现顺序与 `!important`
//! 参与级联决胜；无 CSS 对应属性或类型不匹配的声明显式返回 [`ResolveError::UnsupportedInlineDecl`]，
//! 不静默丢弃。

use zenui_css::parser::parse_inline_style;

use crate::theme::Theme;
use crate::token::{RadiusValue, TokenId, TokenValue};
use crate::{
    AlignSelf, BorderStyle, Color, ContainerType, Display, GridAutoFlow, GridSpan, GridTemplate,
    GridTrack, ImageAlignX, ImageAlignY, Length, LengthUnit, LoopAnimation, ObjectFit, Overflow,
    PaintTransform, Position, Property, StyleValue, TextAlign, TextDecoration, TextOverflow,
    TextWrapMode, WordBreak,
};

use super::InlineDecl;
use super::facts::{Environment, ResolveError};
use super::types::{CascadeDirection, ColorSchemePref};
use super::value::Decl;

/// 将 `layers.inline` 全部声明（含统一 [`Decl`] 与旧类型化声明）降级为带单调顺序键的级联 [`Decl`] 列表。
pub(crate) fn lower_inline_batch(
    inline: &[InlineDecl],
    env: &Environment,
) -> Result<Vec<(u32, Decl)>, ResolveError> {
    let mut out = Vec::with_capacity(inline.len());
    // `ObjectPositionX` / `ObjectPositionY` 共同映射到单个 CSS 属性 `object-position`，
    // 按 normal 与 `!important` 两条轨道各自保留最后一次写入，避免后写轴覆盖先写轴。
    let mut norm_obj_x: Option<ImageAlignX> = None;
    let mut norm_obj_y: Option<ImageAlignY> = None;
    let mut norm_obj_order: Option<u32> = None;
    let mut imp_obj_x: Option<ImageAlignX> = None;
    let mut imp_obj_y: Option<ImageAlignY> = None;
    let mut imp_obj_order: Option<u32> = None;

    for (idx, item) in inline.iter().enumerate() {
        let base_order = u32::try_from(idx).unwrap_or(u32::MAX / 4).saturating_mul(4);
        if let Some(decl) = item.as_decl() {
            out.push((base_order, decl));
            continue;
        }
        let Some(property) = item.property() else {
            continue;
        };
        let Some(raw_value) = item.value() else {
            continue;
        };
        let important = item.important();
        let value = unwrap_token(property, raw_value)?;

        match (property, value) {
            (Property::ObjectPositionX, StyleValue::ImageAlignX(ax)) => {
                if important {
                    imp_obj_x = Some(ax);
                    imp_obj_order = Some(base_order);
                } else {
                    norm_obj_x = Some(ax);
                    norm_obj_order = Some(base_order);
                }
                continue;
            }
            (Property::ObjectPositionY, StyleValue::ImageAlignY(ay)) => {
                if important {
                    imp_obj_y = Some(ay);
                    imp_obj_order = Some(base_order);
                } else {
                    norm_obj_y = Some(ay);
                    norm_obj_order = Some(base_order);
                }
                continue;
            }
            _ => {}
        }

        let pairs = lower_legacy_pair(property, value, env)?;
        for (sub_idx, (css_prop, css_val)) in pairs.into_iter().enumerate() {
            let decl = parse_single_decl(css_prop, &css_val, important, property)?;
            let order = base_order.saturating_add(u32::try_from(sub_idx).unwrap_or(3));
            out.push((order, decl));
        }
    }

    if let Some(order) = norm_obj_order {
        let css_val = format_object_position(norm_obj_x, norm_obj_y, env.direction);
        let decl = parse_single_decl(
            "object-position",
            &css_val,
            false,
            Property::ObjectPositionX,
        )?;
        out.push((order, decl));
    }
    if let Some(order) = imp_obj_order {
        let css_val = format_object_position(
            imp_obj_x.or(norm_obj_x),
            imp_obj_y.or(norm_obj_y),
            env.direction,
        );
        let decl = parse_single_decl("object-position", &css_val, true, Property::ObjectPositionX)?;
        out.push((order, decl));
    }

    Ok(out)
}

fn unsupported(property: Property, detail: impl Into<String>) -> ResolveError {
    ResolveError::UnsupportedInlineDecl {
        property: format!("{property:?}"),
        detail: detail.into(),
    }
}

fn parse_single_decl(
    css_prop: &str,
    css_val: &str,
    important: bool,
    source_prop: Property,
) -> Result<Decl, ResolveError> {
    let text = if important {
        format!("{css_prop}: {css_val} !important")
    } else {
        format!("{css_prop}: {css_val}")
    };
    let parsed = parse_inline_style(&text)
        .map_err(|e| unsupported(source_prop, format!("failed to parse `{text}`: {e}")))?;
    let [decl] = parsed.as_slice() else {
        return Err(unsupported(
            source_prop,
            format!("expected single declaration for `{text}`"),
        ));
    };
    Decl::try_from_parsed(decl).map_err(|e| ResolveError::InternCapacity(e.to_string()))
}

fn unwrap_token(property: Property, value: StyleValue) -> Result<StyleValue, ResolveError> {
    let StyleValue::Token(token_id) = value else {
        return Ok(value);
    };
    if let TokenId::Color(ct) = token_id {
        return match property {
            Property::Background
            | Property::TextColor
            | Property::BorderColor
            | Property::OutlineColor => Ok(StyleValue::Color(Color::Token(ct))),
            _ => Err(unsupported(
                property,
                format!("color token `{}` does not match property", token_id.name()),
            )),
        };
    }
    let base = token_id.descriptor().base();
    match (property, base) {
        (
            Property::PaddingX
            | Property::PaddingY
            | Property::PaddingTop
            | Property::PaddingRight
            | Property::PaddingBottom
            | Property::PaddingLeft
            | Property::Gap
            | Property::RowGap
            | Property::ColumnGap
            | Property::MinWidth
            | Property::MinHeight
            | Property::MaxWidth
            | Property::MaxHeight
            | Property::Width
            | Property::Height
            | Property::InsetTop
            | Property::InsetRight
            | Property::InsetBottom
            | Property::InsetLeft
            | Property::OutlineOffset,
            TokenValue::Spacing(points),
        ) => Ok(StyleValue::Points(points)),
        (
            Property::GridTemplateColumns | Property::GridTemplateRows,
            TokenValue::Spacing(points),
        ) => Ok(StyleValue::GridTemplate(GridTemplate::single(
            GridTrack::Fixed(points),
        ))),
        (Property::GridAutoColumns | Property::GridAutoRows, TokenValue::Spacing(points)) => {
            Ok(StyleValue::GridTrack(GridTrack::Fixed(points)))
        }
        (Property::Radius | Property::OutlineRadius, TokenValue::Radius(r)) => {
            Ok(StyleValue::Radius(r))
        }
        (Property::ZIndex, TokenValue::ZLayer(layer)) => Ok(StyleValue::ZIndex(layer)),
        (Property::ScrollbarWidth, TokenValue::ScrollbarWidth(points)) => {
            Ok(StyleValue::Points(points))
        }
        (Property::FontSize, TokenValue::FontSize(points)) => Ok(StyleValue::Points(points)),
        (Property::FontWeight, TokenValue::FontWeight(weight)) => Ok(StyleValue::Weight(weight)),
        (Property::LineHeight, TokenValue::LineHeight(lh)) => Ok(StyleValue::LineHeight(lh)),
        (Property::LetterSpacing, TokenValue::LetterSpacing(ls)) => {
            Ok(StyleValue::LetterSpacing(ls))
        }
        (
            Property::BorderWidth
            | Property::BorderTop
            | Property::BorderRight
            | Property::BorderBottom
            | Property::BorderLeft
            | Property::IconStroke
            | Property::OutlineWidth,
            TokenValue::BorderWidth(points),
        ) => Ok(StyleValue::Points(points)),
        (Property::Shadow, TokenValue::Shadow(sh)) => Ok(StyleValue::Shadow(sh)),
        (Property::Opacity, TokenValue::Opacity(pct)) => Ok(StyleValue::Opacity(pct)),
        (Property::Transform, TokenValue::Transform(tr)) => Ok(StyleValue::Transform(tr)),
        _ => Err(unsupported(
            property,
            format!("token `{}` does not match property", token_id.name()),
        )),
    }
}

fn lower_legacy_pair(
    property: Property,
    value: StyleValue,
    env: &Environment,
) -> Result<Vec<(&'static str, String)>, ResolveError> {
    let px = |p: i32| format!("{p}px");
    let non_neg_px = |p: i32| format!("{}px", p.max(0));
    match (property, value) {
        (Property::PaddingX, StyleValue::Points(p)) => Ok(vec![
            ("padding-left", non_neg_px(p)),
            ("padding-right", non_neg_px(p)),
        ]),
        (Property::PaddingY, StyleValue::Points(p)) => Ok(vec![
            ("padding-top", non_neg_px(p)),
            ("padding-bottom", non_neg_px(p)),
        ]),
        (Property::PaddingTop, StyleValue::Points(p)) => Ok(vec![("padding-top", non_neg_px(p))]),
        (Property::PaddingRight, StyleValue::Points(p)) => {
            Ok(vec![("padding-right", non_neg_px(p))])
        }
        (Property::PaddingBottom, StyleValue::Points(p)) => {
            Ok(vec![("padding-bottom", non_neg_px(p))])
        }
        (Property::PaddingLeft, StyleValue::Points(p)) => Ok(vec![("padding-left", non_neg_px(p))]),
        (Property::Gap, StyleValue::Points(p)) => Ok(vec![("gap", non_neg_px(p))]),
        (Property::RowGap, StyleValue::Points(p)) => Ok(vec![("row-gap", non_neg_px(p))]),
        (Property::ColumnGap, StyleValue::Points(p)) => Ok(vec![("column-gap", non_neg_px(p))]),
        (Property::Display, StyleValue::Display(d)) => Ok(vec![(
            "display",
            match d {
                Display::Flex => "flex",
                Display::Grid => "grid",
            }
            .to_owned(),
        )]),
        (Property::GridTemplateColumns, StyleValue::GridTemplate(t)) => {
            Ok(vec![("grid-template-columns", format_grid_template(t))])
        }
        (Property::GridTemplateRows, StyleValue::GridTemplate(t)) => {
            Ok(vec![("grid-template-rows", format_grid_template(t))])
        }
        (Property::GridAutoColumns, StyleValue::GridTrack(t)) => {
            Ok(vec![("grid-auto-columns", format_grid_track(t))])
        }
        (Property::GridAutoRows, StyleValue::GridTrack(t)) => {
            Ok(vec![("grid-auto-rows", format_grid_track(t))])
        }
        (Property::GridAutoFlow, StyleValue::GridAutoFlow(flow)) => Ok(vec![(
            "grid-auto-flow",
            match flow {
                GridAutoFlow::Row => "row",
                GridAutoFlow::Column => "column",
                GridAutoFlow::RowDense => "row dense",
                GridAutoFlow::ColumnDense => "column dense",
            }
            .to_owned(),
        )]),
        (Property::GridColumn, StyleValue::GridSpan(span)) => {
            Ok(vec![("grid-column", format_grid_span(span))])
        }
        (Property::GridRow, StyleValue::GridSpan(span)) => {
            Ok(vec![("grid-row", format_grid_span(span))])
        }
        (Property::FlexDirection, StyleValue::Row) => {
            Ok(vec![("flex-direction", "row".to_owned())])
        }
        (Property::FlexDirection, StyleValue::Column) => {
            Ok(vec![("flex-direction", "column".to_owned())])
        }
        (Property::FlexWrap, StyleValue::Wrap) => Ok(vec![("flex-wrap", "wrap".to_owned())]),
        (Property::AlignItems, StyleValue::CenterItems) => {
            Ok(vec![("align-items", "center".to_owned())])
        }
        (Property::AlignSelf, StyleValue::AlignSelf(a)) => Ok(vec![(
            "align-self",
            match a {
                AlignSelf::Start => "flex-start",
                AlignSelf::Center => "center",
                AlignSelf::End => "flex-end",
                AlignSelf::Stretch => "stretch",
            }
            .to_owned(),
        )]),
        (Property::JustifyContent, StyleValue::SpaceBetween) => {
            Ok(vec![("justify-content", "space-between".to_owned())])
        }
        (Property::JustifyContent, StyleValue::Center) => {
            Ok(vec![("justify-content", "center".to_owned())])
        }
        (Property::Width, StyleValue::FullWidth) => Ok(vec![("width", "100%".to_owned())]),
        (Property::Height, StyleValue::FullHeight) => Ok(vec![("height", "100%".to_owned())]),
        (Property::Width, StyleValue::Points(p)) => Ok(vec![("width", non_neg_px(p))]),
        (Property::Height, StyleValue::Points(p)) => Ok(vec![("height", non_neg_px(p))]),
        (Property::Width, StyleValue::Length(l)) => Ok(vec![("width", format_length(l, true))]),
        (Property::Height, StyleValue::Length(l)) => Ok(vec![("height", format_length(l, true))]),
        (Property::MinWidth, StyleValue::Points(p)) => Ok(vec![("min-width", non_neg_px(p))]),
        (Property::MinHeight, StyleValue::Points(p)) => Ok(vec![("min-height", non_neg_px(p))]),
        (Property::MinWidth, StyleValue::Length(l)) => {
            Ok(vec![("min-width", format_length(l, true))])
        }
        (Property::MinHeight, StyleValue::Length(l)) => {
            Ok(vec![("min-height", format_length(l, true))])
        }
        (Property::MaxWidth, StyleValue::Points(p)) => Ok(vec![("max-width", non_neg_px(p))]),
        (Property::MaxHeight, StyleValue::Points(p)) => Ok(vec![("max-height", non_neg_px(p))]),
        (Property::MaxWidth, StyleValue::Length(l)) => {
            Ok(vec![("max-width", format_length(l, true))])
        }
        (Property::MaxHeight, StyleValue::Length(l)) => {
            Ok(vec![("max-height", format_length(l, true))])
        }
        (Property::Position, StyleValue::Position(pos)) => Ok(vec![(
            "position",
            match pos {
                Position::Static => "static",
                Position::Relative => "relative",
                Position::Absolute => "absolute",
            }
            .to_owned(),
        )]),
        (Property::InsetTop, StyleValue::Points(p)) => Ok(vec![("top", px(p))]),
        (Property::InsetRight, StyleValue::Points(p)) => Ok(vec![("right", px(p))]),
        (Property::InsetBottom, StyleValue::Points(p)) => Ok(vec![("bottom", px(p))]),
        (Property::InsetLeft, StyleValue::Points(p)) => Ok(vec![("left", px(p))]),
        (Property::ZIndex, StyleValue::ZIndex(z)) => Ok(vec![("z-index", z.to_string())]),
        (Property::OverflowX, StyleValue::Overflow(o)) => {
            Ok(vec![("overflow-x", format_overflow(o).to_owned())])
        }
        (Property::OverflowY, StyleValue::Overflow(o)) => {
            Ok(vec![("overflow-y", format_overflow(o).to_owned())])
        }
        (Property::ScrollbarWidth, StyleValue::Points(p)) => Ok(vec![(
            "scrollbar-width",
            if p <= 0 {
                "none"
            } else if p <= 8 {
                "thin"
            } else {
                "auto"
            }
            .to_owned(),
        )]),
        (Property::AspectRatio, StyleValue::AspectRatio(r)) => Ok(vec![(
            "aspect-ratio",
            format!("{} / {}", r.numerator(), r.denominator()),
        )]),
        (Property::FlexGrow, StyleValue::Grow) => Ok(vec![
            ("flex-grow", "1".to_owned()),
            ("flex-shrink", "1".to_owned()),
            ("flex-basis", "0px".to_owned()),
        ]),
        (Property::FlexShrink, StyleValue::Shrink) => Ok(vec![("flex-shrink", "0".to_owned())]),
        (Property::Background, StyleValue::Color(c)) => Ok(vec![(
            "background-color",
            format_legacy_color(c, env.color_scheme),
        )]),
        (Property::TextColor, StyleValue::Color(c)) => {
            Ok(vec![("color", format_legacy_color(c, env.color_scheme))])
        }
        (Property::BorderColor, StyleValue::Color(c)) => Ok(vec![(
            "border-color",
            format_legacy_color(c, env.color_scheme),
        )]),
        (Property::BorderWidth, StyleValue::Points(p)) => Ok(vec![("border-width", non_neg_px(p))]),
        (Property::BorderTop, StyleValue::Points(p)) => {
            Ok(vec![("border-top-width", non_neg_px(p))])
        }
        (Property::BorderRight, StyleValue::Points(p)) => {
            Ok(vec![("border-right-width", non_neg_px(p))])
        }
        (Property::BorderBottom, StyleValue::Points(p)) => {
            Ok(vec![("border-bottom-width", non_neg_px(p))])
        }
        (Property::BorderLeft, StyleValue::Points(p)) => {
            Ok(vec![("border-left-width", non_neg_px(p))])
        }
        (Property::BorderStyle, StyleValue::BorderStyle(bs)) => Ok(vec![(
            "border-style",
            match bs {
                BorderStyle::Solid => "solid",
                BorderStyle::None => "none",
            }
            .to_owned(),
        )]),
        (Property::OutlineWidth, StyleValue::Points(p)) => {
            Ok(vec![("outline-width", non_neg_px(p))])
        }
        (Property::OutlineColor, StyleValue::Color(c)) => Ok(vec![(
            "outline-color",
            format_legacy_color(c, env.color_scheme),
        )]),
        (Property::OutlineOffset, StyleValue::Points(p)) => Ok(vec![("outline-offset", px(p))]),
        (Property::Radius, StyleValue::Points(p)) => Ok(vec![("border-radius", non_neg_px(p))]),
        (Property::Radius, StyleValue::Radius(RadiusValue::Points(p))) => {
            Ok(vec![("border-radius", non_neg_px(p))])
        }
        (Property::Radius, StyleValue::Radius(RadiusValue::Full)) => {
            Ok(vec![("border-radius", "calc(infinity * 1px)".to_owned())])
        }
        (Property::Opacity, StyleValue::Opacity(pct)) => Ok(vec![(
            "opacity",
            format!("{}", f64::from(pct.min(100)) / 100.0),
        )]),
        (Property::FontSize, StyleValue::Points(p)) => Ok(vec![("font-size", non_neg_px(p))]),
        (Property::FontWeight, StyleValue::Weight(w)) => Ok(vec![("font-weight", w.to_string())]),
        (Property::LineHeight, StyleValue::LineHeight(lh)) => Ok(vec![(
            "line-height",
            format!("{}", f64::from(lh.fixed().max(0)) / 64.0),
        )]),
        (Property::TextAlign, StyleValue::TextAlign(ta)) => Ok(vec![(
            "text-align",
            match ta {
                TextAlign::Start => "start",
                TextAlign::Left => "left",
                TextAlign::Center => "center",
                TextAlign::Right => "right",
                TextAlign::End => "end",
            }
            .to_owned(),
        )]),
        (Property::TextDecoration, StyleValue::TextDecoration(td)) => Ok(vec![(
            "text-decoration-line",
            match td {
                TextDecoration::None => "none",
                TextDecoration::Underline => "underline",
                TextDecoration::LineThrough => "line-through",
            }
            .to_owned(),
        )]),
        (Property::TextOverflow, StyleValue::TextOverflow(to)) => Ok(vec![(
            "text-overflow",
            match to {
                TextOverflow::Clip => "clip",
                TextOverflow::Ellipsis => "ellipsis",
            }
            .to_owned(),
        )]),
        (Property::LineClamp, StyleValue::LineClamp(n)) => {
            Ok(vec![("-webkit-line-clamp", n.max(1).to_string())])
        }
        (Property::LetterSpacing, StyleValue::LetterSpacing(ls)) => Ok(vec![(
            "letter-spacing",
            format!("{}em", f64::from(ls.fixed()) / 64.0),
        )]),
        (Property::WordBreak, StyleValue::WordBreak(wb)) => Ok(vec![(
            "word-break",
            match wb {
                WordBreak::Normal => "normal",
                WordBreak::BreakAll => "break-all",
                WordBreak::KeepAll => "keep-all",
            }
            .to_owned(),
        )]),
        (Property::TextWrap, StyleValue::TextWrap(tw)) => Ok(vec![(
            "text-wrap-mode",
            match tw {
                TextWrapMode::Wrap => "wrap",
                TextWrapMode::NoWrap => "nowrap",
            }
            .to_owned(),
        )]),
        (Property::OverflowWrap, StyleValue::OverflowWrap(ow)) => Ok(vec![(
            "overflow-wrap",
            match ow {
                crate::OverflowWrap::Normal => "normal",
                crate::OverflowWrap::BreakWord => "break-word",
                crate::OverflowWrap::Anywhere => "anywhere",
            }
            .to_owned(),
        )]),
        (Property::MirrorInRtl, StyleValue::MirrorInRtl) => Ok(vec![(
            "transform",
            if env.direction == CascadeDirection::Rtl {
                "scaleX(-1)"
            } else {
                "none"
            }
            .to_owned(),
        )]),
        (Property::IconStroke, StyleValue::Points(p)) => Ok(vec![("stroke-width", non_neg_px(p))]),
        (Property::ObjectFit, StyleValue::ObjectFit(of)) => Ok(vec![(
            "object-fit",
            match of {
                ObjectFit::Contain => "contain",
                ObjectFit::Cover => "cover",
                ObjectFit::Fill => "fill",
                ObjectFit::None => "none",
                ObjectFit::ScaleDown => "scale-down",
            }
            .to_owned(),
        )]),
        (Property::Container, StyleValue::Container(ct)) => Ok(vec![(
            "container-type",
            match ct {
                ContainerType::InlineSize => "inline-size",
                ContainerType::Size => "size",
            }
            .to_owned(),
        )]),
        (Property::Cursor, StyleValue::Cursor(c)) => Ok(vec![(
            "cursor",
            c.class_token()
                .strip_prefix("cursor-")
                .unwrap_or("default")
                .to_owned(),
        )]),
        (Property::Shadow, StyleValue::Shadow(sh)) => {
            if sh.offset_x() == 0 && sh.offset_y() == 0 && sh.blur() == 0 && sh.spread() == 0 {
                Ok(vec![("box-shadow", "none".to_owned())])
            } else {
                Ok(vec![(
                    "box-shadow",
                    format!(
                        "{}px {}px {}px {}px {}",
                        sh.offset_x(),
                        sh.offset_y(),
                        sh.blur().max(0),
                        sh.spread(),
                        format_legacy_color(Color::Token(sh.color()), env.color_scheme)
                    ),
                )])
            }
        }
        (Property::Transform, StyleValue::Transform(tr)) => {
            Ok(vec![("transform", format_paint_transform(tr))])
        }
        (Property::Transition, StyleValue::Transition(t)) => {
            let ms = match t.duration().descriptor().base() {
                TokenValue::MotionDuration(ms) => ms,
                _ => 0,
            };
            let easing = match t.easing().descriptor().base() {
                TokenValue::MotionEasing(cb) => format!(
                    "cubic-bezier({}, {}, {}, {})",
                    f64::from(cb.x1()) / 1000.0,
                    f64::from(cb.y1()) / 1000.0,
                    f64::from(cb.x2()) / 1000.0,
                    f64::from(cb.y2()) / 1000.0,
                ),
                _ => "ease".to_owned(),
            };
            Ok(vec![
                ("transition-duration", format!("{ms}ms")),
                ("transition-timing-function", easing),
            ])
        }
        (Property::Animation, StyleValue::Animation(a)) => Ok(vec![(
            "animation",
            match a {
                LoopAnimation::None => "none",
                LoopAnimation::Spin => "spin 1s linear infinite",
                LoopAnimation::Pulse => "pulse 1.6s ease-in-out infinite",
            }
            .to_owned(),
        )]),
        (Property::OutlineRadius, _) => Err(unsupported(
            property,
            "legacy `OutlineRadius` has no standard CSS property equivalent",
        )),
        _ => Err(unsupported(
            property,
            format!("incompatible legacy value `{value:?}` for property `{property:?}`"),
        )),
    }
}

fn format_overflow(o: Overflow) -> &'static str {
    match o {
        Overflow::Visible => "visible",
        Overflow::Hidden => "hidden",
        Overflow::Scroll => "scroll",
        Overflow::Auto => "auto",
    }
}

fn format_length(l: Length, non_negative: bool) -> String {
    let raw = f64::from(l.fixed()) / 64.0;
    let v = if non_negative { raw.max(0.0) } else { raw };
    match l.unit() {
        LengthUnit::Points => format!("{v}px"),
        LengthUnit::Em => format!("{v}em"),
        LengthUnit::Percent => format!("{v}%"),
    }
}

fn format_grid_track(track: GridTrack) -> String {
    match track {
        GridTrack::Auto => "auto".to_owned(),
        GridTrack::MinContent => "min-content".to_owned(),
        GridTrack::MaxContent => "max-content".to_owned(),
        GridTrack::Fixed(points) => format!("{}px", points.max(0)),
        GridTrack::Fraction(n) => format!("minmax(0px, {}fr)", n.max(1)),
    }
}

fn format_grid_template(template: GridTemplate) -> String {
    match template {
        GridTemplate::None => "none".to_owned(),
        GridTemplate::Single(t) => format_grid_track(t),
        GridTemplate::Repeat { count: 0, .. } => "none".to_owned(),
        GridTemplate::Repeat { count, track } => {
            format!("repeat({count}, {})", format_grid_track(track))
        }
    }
}

fn format_grid_span(span: GridSpan) -> String {
    match span {
        GridSpan::Full => "1 / -1".to_owned(),
        GridSpan::Tracks(0) => "auto".to_owned(),
        GridSpan::Tracks(n) => format!("span {n} / span {n}"),
    }
}

fn format_rgba(rgba: [u8; 4]) -> String {
    let [r, g, b, a] = rgba;
    if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("rgb({r} {g} {b} / {})", f64::from(a) / 255.0)
    }
}

fn scale_alpha(alpha: u8, percent: u8) -> u8 {
    let scaled = (u32::from(alpha) * u32::from(percent.min(100)) + 50) / 100;
    u8::try_from(scaled).unwrap_or(u8::MAX)
}

fn format_legacy_color(color: Color, scheme: ColorSchemePref) -> String {
    match color {
        Color::Literal(rgba) => format_rgba(rgba),
        Color::Token(ct) | Color::TokenAlpha(ct, _) => {
            let alpha_pct = match color {
                Color::TokenAlpha(_, pct) => Some(pct),
                _ => None,
            };
            let theme = match scheme {
                ColorSchemePref::Light => Theme::light(),
                ColorSchemePref::Dark => Theme::dark(),
            };
            let mut rgba = theme.color(ct).unwrap_or([0, 0, 0, 255]);
            if let Some(pct) = alpha_pct {
                rgba[3] = scale_alpha(rgba[3], pct);
            }
            format_rgba(rgba)
        }
    }
}

fn format_paint_transform(tr: PaintTransform) -> String {
    if tr.is_identity() {
        return "none".to_owned();
    }
    let mut parts = Vec::new();
    let tx = f64::from(tr.translate_x());
    let ty = f64::from(tr.translate_y());
    if tx != 0.0 || ty != 0.0 {
        parts.push(format!("translate({tx}px, {ty}px)"));
    }
    let rot = f64::from(tr.rotate_degrees());
    if rot != 0.0 {
        parts.push(format!("rotate({rot}deg)"));
    }
    let sx = f64::from(tr.scale_x());
    let sy = f64::from(tr.scale_y());
    if sx != 1.0 || sy != 1.0 {
        if (sx - sy).abs() < 1e-6 {
            parts.push(format!("scale({sx})"));
        } else {
            parts.push(format!("scale({sx}, {sy})"));
        }
    }
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(" ")
    }
}

fn format_object_position(
    x: Option<ImageAlignX>,
    y: Option<ImageAlignY>,
    dir: CascadeDirection,
) -> String {
    let x_str = match x.unwrap_or(ImageAlignX::Center) {
        ImageAlignX::Start => {
            if dir == CascadeDirection::Rtl {
                "100%"
            } else {
                "0%"
            }
        }
        ImageAlignX::End => {
            if dir == CascadeDirection::Rtl {
                "0%"
            } else {
                "100%"
            }
        }
        ImageAlignX::Center => "50%",
        ImageAlignX::Left => "0%",
        ImageAlignX::Right => "100%",
    };
    let y_str = match y.unwrap_or(ImageAlignY::Center) {
        ImageAlignY::Start => "0%",
        ImageAlignY::Center => "50%",
        ImageAlignY::End => "100%",
    };
    format!("{x_str} {y_str}")
}

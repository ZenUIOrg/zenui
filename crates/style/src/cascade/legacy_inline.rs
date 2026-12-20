//! 旧类型化 [`InlineDecl::new`]（[`Property`] + [`StyleValue`]）到统一 CSS 级联 [`Decl`] 的零解析直连降级。
//!
//! 遵循 ADR-0073 与不变量 2（帧路径零 CSS 文本解析）：
//! - 标量数值、长度、百分比、字面色与比例直接构造内联 `Copy` [`Decl`]（零堆分配、零 `VALUE_POOL` 锁）；
//! - 关键字与复合值（网格轨道、阴影、变换、动效与主题色令牌）直接构造 [`CssValue`] 语法树，
//!   完全不调用 `parse_inline_style`；
//! - `Color::Token` / `Color::TokenAlpha` 经 `Resolve` 管线求值时：若不完整自定义 [`Theme`] 已登记
//!   缺失该语义色，发射裸 `var(--color-<slug>)` 以触发显式缺失令牌错误；在完整主题或空 `ThemeVars`
//!   独立求值环境下发射 `var(--color-<slug>, light-dark(...))`（带透明度时包一层 `color-mix(in srgb, ...)`），
//!   兼顾实时主题覆写与元素级 `color-scheme` 跟随。

use zenui_css::value::{
    CalcConst, CalcExpr, ColorMixStop, ColorSpace, CssColor, CssValue, ListSeparator, Unit,
};

use crate::theme::Theme;
use crate::theme::cascade_bridge::{color_token_css_var, format_rgba_css};
use crate::token::{RadiusValue, TokenId, TokenValue};
use crate::{
    AlignSelf, BorderStyle, Color, ContainerType, Display, GridAutoFlow, GridSpan, GridTemplate,
    GridTrack, Length, LengthUnit, LoopAnimation, ObjectFit, Overflow, PaintTransform, Position,
    Property, StyleValue, TextAlign, TextDecoration, TextOverflow, TextWrapMode, WordBreak,
};

use super::InlineDecl;
use super::facts::{ResolveError, ThemeVars};
use super::property::{PropertyId, StandardProperty};
use super::value::{CompactColor, CompactUnit, Decl, F32Bits, PreparedDecl, Value};

enum StagedInline {
    Direct(u32, Decl, bool),
    Prepared { order: u32, decl_idx: usize },
}

enum LoweredDecl {
    Inline(StandardProperty, Value),
    Ast {
        prop: StandardProperty,
        css: CssValue,
        raw: String,
    },
}

/// 无锁检查一条旧类型化 `(Property, StyleValue)` 是否存在对应的统一级联 [`Decl`] 降级映射。
///
/// 不触碰全局 `VALUE_POOL` 或属性驻留池，供快照阶段轻量过滤响应式 `style:*` 声明。
#[must_use]
pub fn supports_typed_inline_decl(property: Property, raw_value: StyleValue) -> bool {
    unwrap_token(property, raw_value)
        .and_then(|value| lower_legacy_pair(property, value, None))
        .is_ok()
}

/// 将单条类型化 `(Property, StyleValue, important)` 直接降级为统一级联 [`Decl`] 列表（零 CSS 文本解析）。
///
/// 该独立入口不感知运行期 [`ThemeVars`]，因此 `Color::Token` / `Color::TokenAlpha` 保留 `light-dark(...)`
/// 回退；需要不完整自定义主题缺失令牌严格报错时，请将 [`InlineDecl::new`] 交给 `Resolve` 管线求值。
///
/// # Errors
///
/// 无 CSS 对应属性、值类型不匹配或驻留池满时返回 [`ResolveError`]。
pub fn lower_typed_inline_to_decls(
    property: Property,
    raw_value: StyleValue,
    important: bool,
) -> Result<Vec<Decl>, ResolveError> {
    let value = unwrap_token(property, raw_value)?;
    let items = lower_legacy_pair(property, value, None)?;
    let mut staged = Vec::with_capacity(items.len());
    let mut prepared: Vec<PreparedDecl> = Vec::new();
    for item in items {
        match item {
            LoweredDecl::Inline(prop, val) => {
                staged.push(Ok(Decl {
                    property: PropertyId::Standard(prop),
                    value: val,
                    important,
                }));
            }
            LoweredDecl::Ast { prop, css, raw } => {
                let idx = prepared.len();
                let prep = Decl::prepare_from_parts(prop.css_name(), &css, &raw, important)
                    .map_err(|e| ResolveError::InternCapacity(e.to_string()))?;
                prepared.push(prep);
                staged.push(Err(idx));
            }
        }
    }
    let committed = if prepared.is_empty() {
        Vec::new()
    } else {
        Decl::commit_prepared_batch(prepared, &[])
            .map_err(|e| ResolveError::InternCapacity(e.to_string()))?
            .0
    };
    Ok(staged
        .into_iter()
        .map(|entry| match entry {
            Ok(decl) => decl,
            Err(idx) => committed[idx],
        })
        .collect())
}

/// 将 `layers.inline` 全部声明（含统一 [`Decl`] 与旧类型化声明）降级为带单调顺序键与来源标志的级联 [`Decl`] 列表。
pub(crate) fn lower_inline_batch(
    inline: &[InlineDecl],
    theme_vars: &ThemeVars,
) -> Result<Vec<(u32, Decl, bool)>, ResolveError> {
    let mut staged = Vec::with_capacity(inline.len());
    let mut prepared: Vec<PreparedDecl> = Vec::new();

    for (idx, item) in inline.iter().enumerate() {
        let base_order = u32::try_from(idx).unwrap_or(u32::MAX / 4).saturating_mul(4);
        if let Some(decl) = item.as_decl() {
            staged.push(StagedInline::Direct(base_order, decl, false));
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

        let lowered = lower_legacy_pair(property, value, Some(theme_vars))?;
        for (sub_idx, entry) in lowered.into_iter().enumerate() {
            let order = base_order.saturating_add(u32::try_from(sub_idx).unwrap_or(3));
            match entry {
                LoweredDecl::Inline(prop, val) => {
                    staged.push(StagedInline::Direct(
                        order,
                        Decl {
                            property: PropertyId::Standard(prop),
                            value: val,
                            important,
                        },
                        true,
                    ));
                }
                LoweredDecl::Ast { prop, css, raw } => {
                    let prep = Decl::prepare_from_parts(prop.css_name(), &css, &raw, important)
                        .map_err(|e| ResolveError::InternCapacity(e.to_string()))?;
                    let decl_idx = prepared.len();
                    prepared.push(prep);
                    staged.push(StagedInline::Prepared { order, decl_idx });
                }
            }
        }
    }

    let committed = if prepared.is_empty() {
        Vec::new()
    } else {
        Decl::commit_prepared_batch(prepared, &[])
            .map_err(|e| ResolveError::InternCapacity(e.to_string()))?
            .0
    };
    let mut out = Vec::with_capacity(staged.len());
    for entry in staged {
        match entry {
            StagedInline::Direct(order, decl, is_legacy) => out.push((order, decl, is_legacy)),
            StagedInline::Prepared { order, decl_idx } => {
                out.push((order, committed[decl_idx], true));
            }
        }
    }

    Ok(out)
}

fn unsupported(property: Property, detail: impl Into<String>) -> ResolveError {
    ResolveError::UnsupportedInlineDecl {
        property: format!("{property:?}"),
        detail: detail.into(),
    }
}

fn px_decl(prop: StandardProperty, p: i32) -> LoweredDecl {
    dim_decl(prop, f64::from(p), CompactUnit::Px, Unit::Px)
}

fn non_neg_px_decl(prop: StandardProperty, p: i32) -> LoweredDecl {
    px_decl(prop, p.max(0))
}

fn dim_decl(prop: StandardProperty, value: f64, cunit: CompactUnit, unit: Unit) -> LoweredDecl {
    if let Some(bits) = F32Bits::from_f64_exact(value) {
        LoweredDecl::Inline(prop, Value::Dimension(bits, cunit))
    } else {
        LoweredDecl::Ast {
            prop,
            css: CssValue::Dimension { value, unit },
            raw: String::new(),
        }
    }
}

fn num_decl(prop: StandardProperty, value: f64) -> LoweredDecl {
    if let Some(bits) = F32Bits::from_f64_exact(value) {
        LoweredDecl::Inline(prop, Value::Number(bits))
    } else {
        LoweredDecl::Ast {
            prop,
            css: CssValue::Number(value),
            raw: String::new(),
        }
    }
}

fn pct_decl(prop: StandardProperty, pct: f64) -> LoweredDecl {
    if let Some(bits) = F32Bits::from_f64_exact(pct) {
        LoweredDecl::Inline(prop, Value::Percentage(bits))
    } else {
        LoweredDecl::Ast {
            prop,
            css: CssValue::Percentage(pct),
            raw: String::new(),
        }
    }
}

fn ident_decl(prop: StandardProperty, kw: &'static str) -> LoweredDecl {
    LoweredDecl::Ast {
        prop,
        css: CssValue::Ident(kw.to_owned()),
        raw: kw.to_owned(),
    }
}

fn length_decl(prop: StandardProperty, l: Length, non_negative: bool) -> LoweredDecl {
    let raw = f64::from(l.fixed()) / 64.0;
    let v = if non_negative { raw.max(0.0) } else { raw };
    match l.unit() {
        LengthUnit::Points => dim_decl(prop, v, CompactUnit::Px, Unit::Px),
        LengthUnit::Em => dim_decl(prop, v, CompactUnit::Em, Unit::Em),
        LengthUnit::Percent => pct_decl(prop, v),
    }
}

fn color_decl(prop: StandardProperty, color: Color, theme_vars: Option<&ThemeVars>) -> LoweredDecl {
    match color {
        Color::Literal(rgba) => LoweredDecl::Inline(prop, Value::Color(CompactColor::Srgba(rgba))),
        Color::Token(_) | Color::TokenAlpha(_, _) => {
            let (css, raw) = build_token_color_ast(color, theme_vars);
            LoweredDecl::Ast { prop, css, raw }
        }
    }
}

fn build_token_color_ast(color: Color, theme_vars: Option<&ThemeVars>) -> (CssValue, String) {
    match color {
        Color::Literal(rgba) => (CssValue::Color(CssColor::Hex(rgba)), format_rgba_css(rgba)),
        Color::Token(ct) => {
            let var_name = color_token_css_var(ct);
            // 不完整自定义主题已登记缺失该语义色时，不生成 `light-dark(...)` 回退，
            // 让无作者覆写的消费点按契约返回 `MissingThemeToken` → `SceneError::MissingStyleToken`；
            // 空 `ThemeVars` 独立求值环境仍保留 `light-dark(...)` 跟随元素级 `color-scheme`。
            if theme_vars.is_some_and(|tv| tv.is_missing_required(var_name)) {
                let raw = format!("var({var_name})");
                let ast = CssValue::Var {
                    name: var_name.to_owned(),
                    fallback: None,
                    fallback_raw: None,
                };
                return (ast, raw);
            }
            let light = Theme::light().color(ct).unwrap_or([0, 0, 0, 255]);
            let dark = Theme::dark().color(ct).unwrap_or([0, 0, 0, 255]);
            let fb_raw = format!(
                "light-dark({}, {})",
                format_rgba_css(light),
                format_rgba_css(dark)
            );
            let fb_ast = CssValue::Function {
                name: "light-dark".to_owned(),
                args: vec![
                    CssValue::Color(CssColor::Hex(light)),
                    CssValue::Color(CssColor::Hex(dark)),
                ],
            };
            let raw = format!("var({var_name}, {fb_raw})");
            let ast = CssValue::Var {
                name: var_name.to_owned(),
                fallback: Some(Box::new(fb_ast)),
                fallback_raw: Some(fb_raw),
            };
            (ast, raw)
        }
        Color::TokenAlpha(ct, pct) => {
            let pct_clamped = pct.min(100);
            let (base_ast, base_raw) = build_token_color_ast(Color::Token(ct), theme_vars);
            let raw = format!("color-mix(in srgb, {base_raw} {pct_clamped}%, transparent)");
            let ast = CssValue::Color(CssColor::ColorMix {
                space: ColorSpace::Srgb,
                hue_method: None,
                left: Box::new(ColorMixStop {
                    color: base_ast,
                    percentage: Some(CssValue::Percentage(f64::from(pct_clamped))),
                }),
                right: Box::new(ColorMixStop {
                    color: CssValue::Color(CssColor::Named {
                        name: "transparent",
                        rgba: [0, 0, 0, 0],
                        raw: None,
                    }),
                    percentage: None,
                }),
            });
            (ast, raw)
        }
    }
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
    theme_vars: Option<&ThemeVars>,
) -> Result<Vec<LoweredDecl>, ResolveError> {
    use StandardProperty as P;
    match (property, value) {
        (Property::PaddingX, StyleValue::Points(p)) => Ok(vec![
            non_neg_px_decl(P::PaddingLeft, p),
            non_neg_px_decl(P::PaddingRight, p),
        ]),
        (Property::PaddingY, StyleValue::Points(p)) => Ok(vec![
            non_neg_px_decl(P::PaddingTop, p),
            non_neg_px_decl(P::PaddingBottom, p),
        ]),
        (Property::PaddingTop, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::PaddingTop, p)])
        }
        (Property::PaddingRight, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::PaddingRight, p)])
        }
        (Property::PaddingBottom, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::PaddingBottom, p)])
        }
        (Property::PaddingLeft, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::PaddingLeft, p)])
        }
        (Property::Gap, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::Gap, p)]),
        (Property::RowGap, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::RowGap, p)]),
        (Property::ColumnGap, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::ColumnGap, p)]),
        (Property::Display, StyleValue::Display(d)) => Ok(vec![ident_decl(
            P::Display,
            match d {
                Display::Flex => "flex",
                Display::Grid => "grid",
            },
        )]),
        (Property::GridTemplateColumns, StyleValue::GridTemplate(t)) => {
            let (css, raw) = grid_template_ast(t);
            Ok(vec![LoweredDecl::Ast {
                prop: P::GridTemplateColumns,
                css,
                raw,
            }])
        }
        (Property::GridTemplateRows, StyleValue::GridTemplate(t)) => {
            let (css, raw) = grid_template_ast(t);
            Ok(vec![LoweredDecl::Ast {
                prop: P::GridTemplateRows,
                css,
                raw,
            }])
        }
        (Property::GridAutoColumns, StyleValue::GridTrack(t)) => {
            let (css, raw) = grid_track_ast(t);
            Ok(vec![LoweredDecl::Ast {
                prop: P::GridAutoColumns,
                css,
                raw,
            }])
        }
        (Property::GridAutoRows, StyleValue::GridTrack(t)) => {
            let (css, raw) = grid_track_ast(t);
            Ok(vec![LoweredDecl::Ast {
                prop: P::GridAutoRows,
                css,
                raw,
            }])
        }
        (Property::GridAutoFlow, StyleValue::GridAutoFlow(flow)) => {
            let (css, raw) = match flow {
                GridAutoFlow::Row => (CssValue::Ident("row".to_owned()), "row"),
                GridAutoFlow::Column => (CssValue::Ident("column".to_owned()), "column"),
                GridAutoFlow::RowDense => (
                    CssValue::List {
                        separator: ListSeparator::Space,
                        items: vec![
                            CssValue::Ident("row".to_owned()),
                            CssValue::Ident("dense".to_owned()),
                        ],
                    },
                    "row dense",
                ),
                GridAutoFlow::ColumnDense => (
                    CssValue::List {
                        separator: ListSeparator::Space,
                        items: vec![
                            CssValue::Ident("column".to_owned()),
                            CssValue::Ident("dense".to_owned()),
                        ],
                    },
                    "column dense",
                ),
            };
            Ok(vec![LoweredDecl::Ast {
                prop: P::GridAutoFlow,
                css,
                raw: raw.to_owned(),
            }])
        }
        (Property::GridColumn, StyleValue::GridSpan(span)) => {
            let (css, raw) = grid_span_ast(span);
            Ok(vec![LoweredDecl::Ast {
                prop: P::GridColumn,
                css,
                raw,
            }])
        }
        (Property::GridRow, StyleValue::GridSpan(span)) => {
            let (css, raw) = grid_span_ast(span);
            Ok(vec![LoweredDecl::Ast {
                prop: P::GridRow,
                css,
                raw,
            }])
        }
        (Property::FlexDirection, StyleValue::Row) => Ok(vec![ident_decl(P::FlexDirection, "row")]),
        (Property::FlexDirection, StyleValue::Column) => {
            Ok(vec![ident_decl(P::FlexDirection, "column")])
        }
        (Property::FlexWrap, StyleValue::Wrap) => Ok(vec![ident_decl(P::FlexWrap, "wrap")]),
        (Property::AlignItems, StyleValue::CenterItems) => {
            Ok(vec![ident_decl(P::AlignItems, "center")])
        }
        (Property::AlignSelf, StyleValue::AlignSelf(a)) => Ok(vec![ident_decl(
            P::AlignSelf,
            match a {
                AlignSelf::Start => "flex-start",
                AlignSelf::Center => "center",
                AlignSelf::End => "flex-end",
                AlignSelf::Stretch => "stretch",
            },
        )]),
        (Property::JustifyContent, StyleValue::SpaceBetween) => {
            Ok(vec![ident_decl(P::JustifyContent, "space-between")])
        }
        (Property::JustifyContent, StyleValue::Center) => {
            Ok(vec![ident_decl(P::JustifyContent, "center")])
        }
        (Property::Width, StyleValue::FullWidth) => Ok(vec![pct_decl(P::Width, 100.0)]),
        (Property::Height, StyleValue::FullHeight) => Ok(vec![pct_decl(P::Height, 100.0)]),
        (Property::Width, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::Width, p)]),
        (Property::Height, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::Height, p)]),
        (Property::Width, StyleValue::Length(l)) => Ok(vec![length_decl(P::Width, l, true)]),
        (Property::Height, StyleValue::Length(l)) => Ok(vec![length_decl(P::Height, l, true)]),
        (Property::MinWidth, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::MinWidth, p)]),
        (Property::MinHeight, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::MinHeight, p)]),
        (Property::MinWidth, StyleValue::Length(l)) => Ok(vec![length_decl(P::MinWidth, l, true)]),
        (Property::MinHeight, StyleValue::Length(l)) => {
            Ok(vec![length_decl(P::MinHeight, l, true)])
        }
        (Property::MaxWidth, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::MaxWidth, p)]),
        (Property::MaxHeight, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::MaxHeight, p)]),
        (Property::MaxWidth, StyleValue::Length(l)) => Ok(vec![length_decl(P::MaxWidth, l, true)]),
        (Property::MaxHeight, StyleValue::Length(l)) => {
            Ok(vec![length_decl(P::MaxHeight, l, true)])
        }
        (Property::Position, StyleValue::Position(pos)) => Ok(vec![ident_decl(
            P::Position,
            match pos {
                Position::Static => "static",
                Position::Relative => "relative",
                Position::Absolute => "absolute",
            },
        )]),
        (Property::InsetTop, StyleValue::Points(p)) => Ok(vec![px_decl(P::Top, p)]),
        (Property::InsetRight, StyleValue::Points(p)) => Ok(vec![px_decl(P::Right, p)]),
        (Property::InsetBottom, StyleValue::Points(p)) => Ok(vec![px_decl(P::Bottom, p)]),
        (Property::InsetLeft, StyleValue::Points(p)) => Ok(vec![px_decl(P::Left, p)]),
        (Property::ZIndex, StyleValue::ZIndex(z)) => Ok(vec![num_decl(P::ZIndex, f64::from(z))]),
        (Property::OverflowX, StyleValue::Overflow(o)) => {
            Ok(vec![ident_decl(P::OverflowX, format_overflow(o))])
        }
        (Property::OverflowY, StyleValue::Overflow(o)) => {
            Ok(vec![ident_decl(P::OverflowY, format_overflow(o))])
        }
        (Property::ScrollbarWidth, StyleValue::Points(p)) => Ok(vec![ident_decl(
            P::ScrollbarWidth,
            if p <= 0 {
                "none"
            } else if p < 8 {
                "thin"
            } else {
                "auto"
            },
        )]),
        (Property::AspectRatio, StyleValue::AspectRatio(r)) => {
            let n = f64::from(r.numerator());
            let d = f64::from(r.denominator());
            if let (Some(nb), Some(db)) = (F32Bits::from_f64_exact(n), F32Bits::from_f64_exact(d)) {
                Ok(vec![LoweredDecl::Inline(
                    P::AspectRatio,
                    Value::Ratio(nb, db),
                )])
            } else {
                Ok(vec![LoweredDecl::Ast {
                    prop: P::AspectRatio,
                    css: CssValue::Ratio {
                        numerator: n,
                        denominator: d,
                    },
                    raw: format!("{} / {}", r.numerator(), r.denominator()),
                }])
            }
        }
        (Property::FlexGrow, StyleValue::Grow) => Ok(vec![LoweredDecl::Ast {
            prop: P::Flex,
            css: CssValue::List {
                separator: ListSeparator::Space,
                items: vec![
                    CssValue::Number(1.0),
                    CssValue::Number(1.0),
                    CssValue::Dimension {
                        value: 0.0,
                        unit: Unit::Px,
                    },
                ],
            },
            raw: "1 1 0px".to_owned(),
        }]),
        (Property::FlexShrink, StyleValue::Shrink) => Ok(vec![num_decl(P::FlexShrink, 0.0)]),
        (Property::Background, StyleValue::Color(c)) => {
            Ok(vec![color_decl(P::BackgroundColor, c, theme_vars)])
        }
        (Property::TextColor, StyleValue::Color(c)) => {
            Ok(vec![color_decl(P::Color, c, theme_vars)])
        }
        (Property::BorderColor, StyleValue::Color(c)) => {
            Ok(vec![color_decl(P::BorderColor, c, theme_vars)])
        }
        (Property::BorderWidth, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::BorderWidth, p)])
        }
        (Property::BorderTop, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::BorderTopWidth, p)])
        }
        (Property::BorderRight, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::BorderRightWidth, p)])
        }
        (Property::BorderBottom, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::BorderBottomWidth, p)])
        }
        (Property::BorderLeft, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::BorderLeftWidth, p)])
        }
        (Property::BorderStyle, StyleValue::BorderStyle(bs)) => Ok(vec![ident_decl(
            P::BorderStyle,
            match bs {
                BorderStyle::Solid => "solid",
                BorderStyle::None => "none",
            },
        )]),
        (Property::OutlineWidth, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::OutlineWidth, p)])
        }
        (Property::OutlineColor, StyleValue::Color(c)) => {
            Ok(vec![color_decl(P::OutlineColor, c, theme_vars)])
        }
        (Property::OutlineOffset, StyleValue::Points(p)) => Ok(vec![px_decl(P::OutlineOffset, p)]),
        (Property::Radius, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::BorderRadius, p)]),
        (Property::Radius, StyleValue::Radius(RadiusValue::Points(p))) => {
            Ok(vec![non_neg_px_decl(P::BorderRadius, p)])
        }
        (Property::Radius, StyleValue::Radius(RadiusValue::Full)) => Ok(vec![LoweredDecl::Ast {
            prop: P::BorderRadius,
            css: CssValue::Calc(CalcExpr::Mul(
                Box::new(CalcExpr::Const(CalcConst::Infinity)),
                Box::new(CalcExpr::Dimension {
                    value: 1.0,
                    unit: Unit::Px,
                }),
            )),
            raw: "calc(infinity * 1px)".to_owned(),
        }]),
        (Property::Opacity, StyleValue::Opacity(pct)) => {
            Ok(vec![num_decl(P::Opacity, f64::from(pct.min(100)) / 100.0)])
        }
        (Property::FontSize, StyleValue::Points(p)) => Ok(vec![non_neg_px_decl(P::FontSize, p)]),
        (Property::FontWeight, StyleValue::Weight(w)) => {
            Ok(vec![num_decl(P::FontWeight, f64::from(w))])
        }
        (Property::LineHeight, StyleValue::LineHeight(lh)) => Ok(vec![num_decl(
            P::LineHeight,
            f64::from(lh.fixed().max(0)) / 64.0,
        )]),
        (Property::TextAlign, StyleValue::TextAlign(ta)) => Ok(vec![ident_decl(
            P::TextAlign,
            match ta {
                TextAlign::Start => "start",
                TextAlign::Left => "left",
                TextAlign::Center => "center",
                TextAlign::Right => "right",
                TextAlign::End => "end",
            },
        )]),
        (Property::TextDecoration, StyleValue::TextDecoration(td)) => Ok(vec![ident_decl(
            P::TextDecorationLine,
            match td {
                TextDecoration::None => "none",
                TextDecoration::Underline => "underline",
                TextDecoration::LineThrough => "line-through",
            },
        )]),
        (Property::TextOverflow, StyleValue::TextOverflow(to)) => Ok(vec![ident_decl(
            P::TextOverflow,
            match to {
                TextOverflow::Clip => "clip",
                TextOverflow::Ellipsis => "ellipsis",
            },
        )]),
        (Property::LineClamp, StyleValue::LineClamp(n)) => {
            Ok(vec![num_decl(P::WebkitLineClamp, f64::from(n.max(1)))])
        }
        (Property::LetterSpacing, StyleValue::LetterSpacing(ls)) => Ok(vec![dim_decl(
            P::LetterSpacing,
            f64::from(ls.fixed()) / 64.0,
            CompactUnit::Em,
            Unit::Em,
        )]),
        (Property::WordBreak, StyleValue::WordBreak(wb)) => Ok(vec![ident_decl(
            P::WordBreak,
            match wb {
                WordBreak::Normal => "normal",
                WordBreak::BreakAll => "break-all",
                WordBreak::KeepAll => "keep-all",
            },
        )]),
        (Property::TextWrap, StyleValue::TextWrap(tw)) => Ok(vec![ident_decl(
            P::TextWrapMode,
            match tw {
                TextWrapMode::Wrap => "wrap",
                TextWrapMode::NoWrap => "nowrap",
            },
        )]),
        (Property::OverflowWrap, StyleValue::OverflowWrap(ow)) => Ok(vec![ident_decl(
            P::OverflowWrap,
            match ow {
                crate::OverflowWrap::Normal => "normal",
                crate::OverflowWrap::BreakWord => "break-word",
                crate::OverflowWrap::Anywhere => "anywhere",
            },
        )]),
        (Property::MirrorInRtl, _) => Err(unsupported(
            property,
            "legacy `MirrorInRtl` is an icon-leaf flag with no independent standard CSS property equivalent; migrate to a directional CSS selector (`[dir=rtl]` / `rtl:`) or explicit icon prop",
        )),
        (Property::ObjectPositionX | Property::ObjectPositionY, _) => Err(unsupported(
            property,
            "CSS `object-position` is a single atomic property without independent X/Y longhands; use `InlineDecl::parse_css(\"object-position: ...\", ...)`",
        )),
        (Property::IconStroke, StyleValue::Points(p)) => {
            Ok(vec![non_neg_px_decl(P::StrokeWidth, p)])
        }
        (Property::ObjectFit, StyleValue::ObjectFit(of)) => Ok(vec![ident_decl(
            P::ObjectFit,
            match of {
                ObjectFit::Contain => "contain",
                ObjectFit::Cover => "cover",
                ObjectFit::Fill => "fill",
                ObjectFit::None => "none",
                ObjectFit::ScaleDown => "scale-down",
            },
        )]),
        (Property::Container, StyleValue::Container(ct)) => Ok(vec![ident_decl(
            P::ContainerType,
            match ct {
                ContainerType::InlineSize => "inline-size",
                ContainerType::Size => "size",
            },
        )]),
        (Property::Cursor, StyleValue::Cursor(c)) => {
            let kw = c.class_token().strip_prefix("cursor-").unwrap_or("default");
            Ok(vec![LoweredDecl::Ast {
                prop: P::Cursor,
                css: CssValue::Ident(kw.to_owned()),
                raw: kw.to_owned(),
            }])
        }
        (Property::Shadow, StyleValue::Shadow(sh)) => {
            if sh.offset_x() == 0 && sh.offset_y() == 0 && sh.blur() == 0 && sh.spread() == 0 {
                Ok(vec![ident_decl(P::BoxShadow, "none")])
            } else {
                let (color_ast, color_raw) =
                    build_token_color_ast(Color::Token(sh.color()), theme_vars);
                let ox = f64::from(sh.offset_x());
                let oy = f64::from(sh.offset_y());
                let blur = f64::from(sh.blur().max(0));
                let spread = f64::from(sh.spread());
                let css = CssValue::List {
                    separator: ListSeparator::Space,
                    items: vec![
                        CssValue::Dimension {
                            value: ox,
                            unit: Unit::Px,
                        },
                        CssValue::Dimension {
                            value: oy,
                            unit: Unit::Px,
                        },
                        CssValue::Dimension {
                            value: blur,
                            unit: Unit::Px,
                        },
                        CssValue::Dimension {
                            value: spread,
                            unit: Unit::Px,
                        },
                        color_ast,
                    ],
                };
                let raw = format!(
                    "{}px {}px {}px {}px {color_raw}",
                    sh.offset_x(),
                    sh.offset_y(),
                    sh.blur().max(0),
                    sh.spread()
                );
                Ok(vec![LoweredDecl::Ast {
                    prop: P::BoxShadow,
                    css,
                    raw,
                }])
            }
        }
        (Property::Transform, StyleValue::Transform(tr)) => {
            let (css, raw) = paint_transform_ast(tr);
            Ok(vec![LoweredDecl::Ast {
                prop: P::Transform,
                css,
                raw,
            }])
        }
        (Property::Transition, StyleValue::Transition(t)) => {
            let ms = match t.duration().descriptor().base() {
                TokenValue::MotionDuration(ms) => ms,
                _ => 0,
            };
            let timing = match t.easing().descriptor().base() {
                TokenValue::MotionEasing(cb) => {
                    let x1 = f64::from(cb.x1()) / 1000.0;
                    let y1 = f64::from(cb.y1()) / 1000.0;
                    let x2 = f64::from(cb.x2()) / 1000.0;
                    let y2 = f64::from(cb.y2()) / 1000.0;
                    LoweredDecl::Ast {
                        prop: P::TransitionTimingFunction,
                        css: CssValue::Function {
                            name: "cubic-bezier".to_owned(),
                            args: vec![
                                CssValue::Number(x1),
                                CssValue::Number(y1),
                                CssValue::Number(x2),
                                CssValue::Number(y2),
                            ],
                        },
                        raw: format!("cubic-bezier({x1}, {y1}, {x2}, {y2})"),
                    }
                }
                _ => ident_decl(P::TransitionTimingFunction, "ease"),
            };
            Ok(vec![
                dim_decl(
                    P::TransitionDuration,
                    f64::from(ms),
                    CompactUnit::Ms,
                    Unit::Ms,
                ),
                timing,
            ])
        }
        (Property::Animation, StyleValue::Animation(a)) => {
            let decl = match a {
                LoopAnimation::None => ident_decl(P::Animation, "none"),
                LoopAnimation::Spin => LoweredDecl::Ast {
                    prop: P::Animation,
                    css: CssValue::List {
                        separator: ListSeparator::Space,
                        items: vec![
                            CssValue::Ident("spin".to_owned()),
                            CssValue::Dimension {
                                value: 1.0,
                                unit: Unit::S,
                            },
                            CssValue::Ident("linear".to_owned()),
                            CssValue::Ident("infinite".to_owned()),
                        ],
                    },
                    raw: "spin 1s linear infinite".to_owned(),
                },
                LoopAnimation::Pulse => LoweredDecl::Ast {
                    prop: P::Animation,
                    css: CssValue::List {
                        separator: ListSeparator::Space,
                        items: vec![
                            CssValue::Ident("pulse".to_owned()),
                            CssValue::Dimension {
                                value: 1.6,
                                unit: Unit::S,
                            },
                            CssValue::Ident("ease-in-out".to_owned()),
                            CssValue::Ident("infinite".to_owned()),
                        ],
                    },
                    raw: "pulse 1.6s ease-in-out infinite".to_owned(),
                },
            };
            Ok(vec![decl])
        }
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
        Overflow::Clip => "clip",
        Overflow::Scroll => "scroll",
        Overflow::Auto => "auto",
    }
}

fn grid_track_ast(track: GridTrack) -> (CssValue, String) {
    match track {
        GridTrack::Auto => (CssValue::Ident("auto".to_owned()), "auto".to_owned()),
        GridTrack::MinContent => (
            CssValue::Ident("min-content".to_owned()),
            "min-content".to_owned(),
        ),
        GridTrack::MaxContent => (
            CssValue::Ident("max-content".to_owned()),
            "max-content".to_owned(),
        ),
        GridTrack::Fixed(points) => {
            let p = points.max(0);
            (
                CssValue::Dimension {
                    value: f64::from(p),
                    unit: Unit::Px,
                },
                format!("{p}px"),
            )
        }
        GridTrack::Fraction(n) => {
            let n = n.max(1);
            (
                CssValue::Function {
                    name: "minmax".to_owned(),
                    args: vec![
                        CssValue::Dimension {
                            value: 0.0,
                            unit: Unit::Px,
                        },
                        CssValue::Dimension {
                            value: f64::from(n),
                            unit: Unit::Fr,
                        },
                    ],
                },
                format!("minmax(0px, {n}fr)"),
            )
        }
    }
}

fn grid_template_ast(template: GridTemplate) -> (CssValue, String) {
    match template {
        GridTemplate::None | GridTemplate::Repeat { count: 0, .. } => {
            (CssValue::Ident("none".to_owned()), "none".to_owned())
        }
        GridTemplate::Single(t) => grid_track_ast(t),
        GridTemplate::Repeat { count, track } => {
            let (inner_css, inner_raw) = grid_track_ast(track);
            (
                CssValue::Function {
                    name: "repeat".to_owned(),
                    args: vec![CssValue::Number(f64::from(count)), inner_css],
                },
                format!("repeat({count}, {inner_raw})"),
            )
        }
    }
}

fn grid_span_ast(span: GridSpan) -> (CssValue, String) {
    match span {
        GridSpan::Full => (
            CssValue::Ratio {
                numerator: 1.0,
                denominator: -1.0,
            },
            "1 / -1".to_owned(),
        ),
        GridSpan::Tracks(0) => (CssValue::Ident("auto".to_owned()), "auto".to_owned()),
        GridSpan::Tracks(n) => (
            CssValue::List {
                separator: ListSeparator::Space,
                items: vec![
                    CssValue::Ident("span".to_owned()),
                    CssValue::Number(f64::from(n)),
                    CssValue::Delim('/'),
                    CssValue::Ident("span".to_owned()),
                    CssValue::Number(f64::from(n)),
                ],
            },
            format!("span {n} / span {n}"),
        ),
    }
}

fn paint_transform_ast(tr: PaintTransform) -> (CssValue, String) {
    // 旧封闭词表的 `Property::Transform` 不含 `none`，恒等变换（如 `scale-100`）仍表示已声明
    // 非 `none` 变换，须下沉为 `scale(1)` 以保留层叠上下文与 `position: fixed` 包含块语义。
    if tr.is_identity() {
        return (
            CssValue::Function {
                name: "scale".to_owned(),
                args: vec![CssValue::Number(1.0)],
            },
            "scale(1)".to_owned(),
        );
    }
    let mut funcs = Vec::new();
    let mut parts = Vec::new();
    let tx = f64::from(tr.translate_x());
    let ty = f64::from(tr.translate_y());
    if tx != 0.0 || ty != 0.0 {
        funcs.push(CssValue::Function {
            name: "translate".to_owned(),
            args: vec![
                CssValue::Dimension {
                    value: tx,
                    unit: Unit::Px,
                },
                CssValue::Dimension {
                    value: ty,
                    unit: Unit::Px,
                },
            ],
        });
        parts.push(format!("translate({tx}px, {ty}px)"));
    }
    let rot = f64::from(tr.rotate_degrees());
    if rot != 0.0 {
        funcs.push(CssValue::Function {
            name: "rotate".to_owned(),
            args: vec![CssValue::Dimension {
                value: rot,
                unit: Unit::Deg,
            }],
        });
        parts.push(format!("rotate({rot}deg)"));
    }
    let sx = f64::from(tr.scale_x());
    let sy = f64::from(tr.scale_y());
    if sx != 1.0 || sy != 1.0 {
        if (sx - sy).abs() < 1e-6 {
            funcs.push(CssValue::Function {
                name: "scale".to_owned(),
                args: vec![CssValue::Number(sx)],
            });
            parts.push(format!("scale({sx})"));
        } else {
            funcs.push(CssValue::Function {
                name: "scale".to_owned(),
                args: vec![CssValue::Number(sx), CssValue::Number(sy)],
            });
            parts.push(format!("scale({sx}, {sy})"));
        }
    }
    match funcs.len() {
        0 => (CssValue::Ident("none".to_owned()), "none".to_owned()),
        1 => (funcs.remove(0), parts.remove(0)),
        _ => (
            CssValue::List {
                separator: ListSeparator::Space,
                items: funcs,
            },
            parts.join(" "),
        ),
    }
}

/// 在伪元素解析路径下仅校验 `layers.inline` 的 `CURRENT` 准入，不将其并入伪元素候选集。
pub(crate) fn validate_inline_for_current(
    inline: &[InlineDecl],
    theme_vars: &ThemeVars,
) -> Result<(), ResolveError> {
    let lowered_inline = lower_inline_batch(inline, theme_vars)?;
    for (_, decl, is_legacy) in lowered_inline {
        super::capability_resolve::check_compiled_decl_for_current(
            decl,
            is_legacy,
            super::capability::RuleTargetContext::INLINE,
        )?;
    }
    Ok(())
}

/// 将 `layers.inline` 下沉为标准/自定义属性的 `RawCandidate` 并按当前能力矩阵校验。
pub(crate) fn collect_inline_candidates(
    inline: &[InlineDecl],
    theme_vars: &ThemeVars,
    is_current: bool,
    inline_ll: u32,
    raw_custom: &mut std::collections::BTreeMap<
        super::property::CustomPropId,
        Vec<super::resolve::RawCandidate>,
    >,
    raw_standard: &mut Vec<super::resolve::RawCandidate>,
) -> Result<(), ResolveError> {
    let lowered_inline = lower_inline_batch(inline, theme_vars)?;
    for (order, decl, is_legacy) in lowered_inline {
        if is_current {
            super::capability_resolve::check_compiled_decl_for_current(
                decl,
                is_legacy,
                super::capability::RuleTargetContext::INLINE,
            )?;
        } else if !super::capability_resolve::allows_inline_decl_in_full_cascade(decl) {
            continue;
        }
        let importance = if decl.important {
            super::Importance::Important
        } else {
            super::Importance::Normal
        };
        let key = super::sheet::CascadeKey::new(
            super::Origin::Inline,
            importance,
            0,
            super::sheet::CascadeSpecificity::ZERO,
            0,
            0,
            order,
        );
        let cand = super::resolve::RawCandidate {
            key,
            logical_layer: inline_ll,
            decl,
            label: None,
            from_legacy_inline: is_legacy,
            from_default_sheet: false,
        };
        match decl.property {
            PropertyId::Custom(id) => raw_custom.entry(id).or_default().push(cand),
            PropertyId::Standard(_) => raw_standard.push(cand),
        }
    }
    Ok(())
}

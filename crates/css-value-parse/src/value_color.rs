//! CSS 颜色函数（`rgb`/`rgba`/`hsl`/`hsla`/`oklch`/`color-mix`）的严格通道文法解析。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::value::{
    CalcExpr, ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod, ListSeparator,
    Unit, parse_component_depth, parse_space_list_depth, split_top_level_commas,
};
use crate::value_color_rel::{parse_relative_color_generic, starts_with_var_call};
pub use zenui_css_ir::value::check_relative_color_math_fn;
use zenui_css_ir::value_calc_type::{CalcDimType, infer_calc_dim_type};

fn is_calc_percentage_or_dynamic(expr: &CalcExpr) -> bool {
    match infer_calc_dim_type(expr) {
        Some(CalcDimType::Dynamic) => true,
        Some(CalcDimType::Concrete(v)) => v.is_percentage(),
        None => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelKind {
    /// 数值、百分比、`calc()`、`var()`（空格语法下可含 `none`）。
    NumberOrPercent,
    /// 仅百分比、`calc()`、`var()`（传统逗号 `hsl()` 的饱和度/亮度）。
    PercentOnly,
    /// 数值、角度、`calc()`、`var()`（空格语法下可含 `none`）。
    AngleOrNumber,
}

fn is_valid_channel(value: &CssValue, kind: ChannelKind, allow_none: bool) -> bool {
    match value {
        CssValue::Var { .. } => true,
        CssValue::Calc(expr) => {
            let Some(ty) = infer_calc_dim_type(expr) else {
                return false;
            };
            match (kind, ty) {
                (_, CalcDimType::Dynamic) => true,
                (ChannelKind::NumberOrPercent, CalcDimType::Concrete(v)) => {
                    v.is_number() || v.is_percentage()
                }
                (ChannelKind::PercentOnly, CalcDimType::Concrete(v)) => v.is_percentage(),
                (ChannelKind::AngleOrNumber, CalcDimType::Concrete(v)) => {
                    v.is_number() || (v.is_angle() && v.percent_hint.is_none() && !v.uses_percent)
                }
            }
        }
        CssValue::Ident(kw) if allow_none && kw.eq_ignore_ascii_case("none") => true,
        CssValue::Number(n) if n.is_finite() => {
            matches!(
                kind,
                ChannelKind::NumberOrPercent | ChannelKind::AngleOrNumber
            )
        }
        CssValue::Percentage(p) if p.is_finite() => {
            matches!(
                kind,
                ChannelKind::NumberOrPercent | ChannelKind::PercentOnly
            )
        }
        CssValue::Dimension { value: v, unit }
            if v.is_finite() && matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad) =>
        {
            matches!(kind, ChannelKind::AngleOrNumber)
        }
        _ => false,
    }
}

struct ChannelArgs {
    c1: CssValue,
    c2: CssValue,
    c3: CssValue,
    alpha: Option<CssValue>,
    comma_syntax: bool,
}

fn parse_channel_color_args(
    inner: &[SpannedToken],
    offset: usize,
    fn_name: &str,
    allow_comma: bool,
    depth: usize,
) -> Result<ChannelArgs, ParseError> {
    let comma_parts = split_top_level_commas(inner)?;
    if comma_parts.len() == 3 || comma_parts.len() == 4 {
        if !allow_comma {
            return Err(ParseError::new(
                format!("`{fn_name}()` uses space-separated CSS Color 4 syntax, not commas"),
                offset,
            ));
        }
        let c1 = parse_space_list_depth(comma_parts[0], depth)?;
        let c2 = parse_space_list_depth(comma_parts[1], depth)?;
        let c3 = parse_space_list_depth(comma_parts[2], depth)?;
        if matches!(c1, CssValue::Empty | CssValue::List { .. })
            || matches!(c2, CssValue::Empty | CssValue::List { .. })
            || matches!(c3, CssValue::Empty | CssValue::List { .. })
        {
            return Err(ParseError::new(
                format!("each comma-separated channel in `{fn_name}()` must be a single value"),
                offset,
            ));
        }
        let alpha = if comma_parts.len() == 4 {
            let al = parse_space_list_depth(comma_parts[3], depth)?;
            if matches!(al, CssValue::Empty | CssValue::List { .. }) {
                return Err(ParseError::new(
                    format!("alpha channel in `{fn_name}()` must be a single value"),
                    offset,
                ));
            }
            Some(al)
        } else {
            None
        };
        return Ok(ChannelArgs {
            c1,
            c2,
            c3,
            alpha,
            comma_syntax: true,
        });
    }
    if comma_parts.len() != 1 {
        return Err(ParseError::new(
            format!("`{fn_name}()` expects 3 or 4 channel arguments"),
            offset,
        ));
    }
    let mut items = Vec::new();
    let mut pos = 0;
    let slice = comma_parts[0];
    while pos < slice.len() {
        if matches!(slice[pos].token, CssToken::Whitespace) {
            pos += 1;
            continue;
        }
        items.push(parse_component_depth(slice, &mut pos, depth)?);
    }
    if items.len() == 3 {
        if items.iter().any(|v| matches!(v, CssValue::Delim('/'))) {
            return Err(ParseError::new(
                format!("unexpected `/` in `{fn_name}()` color channels"),
                offset,
            ));
        }
        let mut iter = items.into_iter();
        return Ok(ChannelArgs {
            c1: iter.next().unwrap(),
            c2: iter.next().unwrap(),
            c3: iter.next().unwrap(),
            alpha: None,
            comma_syntax: false,
        });
    }
    if items.len() == 5
        && matches!(items[3], CssValue::Delim('/'))
        && !items[..3].iter().any(|v| matches!(v, CssValue::Delim('/')))
        && !matches!(items[4], CssValue::Delim('/'))
    {
        let mut iter = items.into_iter();
        let c1 = iter.next().unwrap();
        let c2 = iter.next().unwrap();
        let c3 = iter.next().unwrap();
        let _slash = iter.next().unwrap();
        let alpha = iter.next().unwrap();
        return Ok(ChannelArgs {
            c1,
            c2,
            c3,
            alpha: Some(alpha),
            comma_syntax: false,
        });
    }
    Err(ParseError::new(
        format!("`{fn_name}()` expects `c1 c2 c3 [/ alpha]`"),
        offset,
    ))
}

pub(crate) fn parse_rgb(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let args = parse_channel_color_args(inner, offset, "rgb", true, depth)?;
    let allow_none = !args.comma_syntax;
    if !is_valid_channel(&args.c1, ChannelKind::NumberOrPercent, allow_none)
        || !is_valid_channel(&args.c2, ChannelKind::NumberOrPercent, allow_none)
        || !is_valid_channel(&args.c3, ChannelKind::NumberOrPercent, allow_none)
        || args
            .alpha
            .as_ref()
            .is_some_and(|a| !is_valid_channel(a, ChannelKind::NumberOrPercent, allow_none))
    {
        return Err(ParseError::new(
            "invalid channel token in `rgb()`/`rgba()` (expected numbers or percentages)",
            offset,
        ));
    }
    if args.comma_syntax {
        let channels = [&args.c1, &args.c2, &args.c3];
        let is_definite_num = |c: &CssValue| {
            matches!(c, CssValue::Number(_))
                || matches!(
                    c,
                    CssValue::Calc(e)
                        if matches!(infer_calc_dim_type(e), Some(CalcDimType::Concrete(v)) if v.is_number())
                )
        };
        let is_definite_pct = |c: &CssValue| {
            matches!(c, CssValue::Percentage(_))
                || matches!(
                    c,
                    CssValue::Calc(e)
                        if matches!(infer_calc_dim_type(e), Some(CalcDimType::Concrete(v)) if v.is_percentage())
                )
        };
        let has_num = channels.iter().any(|c| is_definite_num(c));
        let has_pct = channels.iter().any(|c| is_definite_pct(c));
        if has_num && has_pct {
            return Err(ParseError::new(
                "legacy comma-separated `rgb()` cannot mix numbers and percentages",
                offset,
            ));
        }
    }
    Ok(CssValue::Color(CssColor::Rgb {
        r: Box::new(args.c1),
        g: Box::new(args.c2),
        b: Box::new(args.c3),
        alpha: args.alpha.map(Box::new),
    }))
}

pub(crate) fn parse_hsl(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let args = parse_channel_color_args(inner, offset, "hsl", true, depth)?;
    let allow_none = !args.comma_syntax;
    // CSS Color 4：传统逗号 `hsl(h, s%, l%)` 要求 S/L 为百分比，现代空格语法
    // `hsl(h s l [/ a])` 允许 `<percentage> | <number> | none`（与 Chrome 实测一致）。
    let sl_kind = if args.comma_syntax {
        ChannelKind::PercentOnly
    } else {
        ChannelKind::NumberOrPercent
    };
    if !is_valid_channel(&args.c1, ChannelKind::AngleOrNumber, allow_none)
        || !is_valid_channel(&args.c2, sl_kind, allow_none)
        || !is_valid_channel(&args.c3, sl_kind, allow_none)
        || args
            .alpha
            .as_ref()
            .is_some_and(|a| !is_valid_channel(a, ChannelKind::NumberOrPercent, allow_none))
    {
        return Err(ParseError::new(
            "invalid channel token in `hsl()`/`hsla()`",
            offset,
        ));
    }
    Ok(CssValue::Color(CssColor::Hsl {
        h: Box::new(args.c1),
        s: Box::new(args.c2),
        l: Box::new(args.c3),
        alpha: args.alpha.map(Box::new),
        legacy_comma: args.comma_syntax,
    }))
}

pub(crate) fn parse_oklch(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let args = parse_channel_color_args(inner, offset, "oklch", false, depth)?;
    if !is_valid_channel(&args.c1, ChannelKind::NumberOrPercent, true)
        || !is_valid_channel(&args.c2, ChannelKind::NumberOrPercent, true)
        || !is_valid_channel(&args.c3, ChannelKind::AngleOrNumber, true)
        || args
            .alpha
            .as_ref()
            .is_some_and(|a| !is_valid_channel(a, ChannelKind::NumberOrPercent, true))
    {
        return Err(ParseError::new(
            "invalid channel token in `oklch()` (expected `L C H [/ alpha]`)",
            offset,
        ));
    }
    Ok(CssValue::Color(CssColor::Oklch {
        l: Box::new(args.c1),
        c: Box::new(args.c2),
        h: Box::new(args.c3),
        alpha: args.alpha.map(Box::new),
    }))
}

fn parse_color_mix_header(
    tokens: &[SpannedToken],
    offset: usize,
) -> Result<(ColorSpace, Option<HueInterpolationMethod>), ParseError> {
    let header: Vec<&CssToken> = tokens
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    match header.as_slice() {
        [CssToken::Ident(in_kw), CssToken::Ident(space_name)]
            if in_kw.eq_ignore_ascii_case("in") =>
        {
            let space = ColorSpace::from_css(space_name).ok_or_else(|| {
                ParseError::new(
                    format!("unsupported `color-mix()` color space `{space_name}`"),
                    offset,
                )
            })?;
            Ok((space, None))
        }
        [
            CssToken::Ident(in_kw),
            CssToken::Ident(space_name),
            CssToken::Ident(method_name),
            CssToken::Ident(hue_kw),
        ] if in_kw.eq_ignore_ascii_case("in") && hue_kw.eq_ignore_ascii_case("hue") => {
            let space = ColorSpace::from_css(space_name).ok_or_else(|| {
                ParseError::new(
                    format!("unsupported `color-mix()` color space `{space_name}`"),
                    offset,
                )
            })?;
            if !space.is_polar() {
                return Err(ParseError::new(
                    format!(
                        "hue interpolation method is only valid for polar color spaces, not `{space_name}`"
                    ),
                    offset,
                ));
            }
            let method = HueInterpolationMethod::from_css(method_name).ok_or_else(|| {
                ParseError::new(
                    format!("unsupported `color-mix()` hue interpolation method `{method_name}`"),
                    offset,
                )
            })?;
            Ok((space, Some(method)))
        }
        _ => Err(ParseError::new(
            "`color-mix()` must start with `in <colorspace> [<shorter|longer|increasing|decreasing> hue]`",
            offset,
        )),
    }
}

pub(crate) fn parse_color_mix(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let parts = split_top_level_commas(inner)?;
    // CSS Color 5：`color-mix()` 的 `<color-interpolation-method>` 可省略，默认使用 `in oklab`。
    let (space, hue_method, left, right) = match parts.as_slice() {
        [left_toks, right_toks] => (
            ColorSpace::Oklab,
            None,
            parse_color_mix_stop(left_toks, offset, depth)?,
            parse_color_mix_stop(right_toks, offset, depth)?,
        ),
        [header_toks, left_toks, right_toks] => {
            let (space, hue_method) = parse_color_mix_header(header_toks, offset)?;
            let left = parse_color_mix_stop(left_toks, offset, depth)?;
            let right = parse_color_mix_stop(right_toks, offset, depth)?;
            (space, hue_method, left, right)
        }
        _ => {
            return Err(ParseError::new(
                "`color-mix()` expects `[in <colorspace>,] <color1>, <color2>`",
                offset,
            ));
        }
    };
    Ok(CssValue::Color(CssColor::ColorMix {
        space,
        hue_method,
        left: Box::new(left),
        right: Box::new(right),
    }))
}

fn is_color_mix_color_like(v: &CssValue) -> bool {
    match v {
        CssValue::Color(_) | CssValue::Var { .. } => true,
        CssValue::Function { name, .. } => matches!(
            name.to_ascii_lowercase().as_str(),
            "rgb"
                | "rgba"
                | "hsl"
                | "hsla"
                | "oklch"
                | "color-mix"
                | "oklab"
                | "lab"
                | "lch"
                | "hwb"
                | "color"
                | "light-dark"
        ),
        _ => false,
    }
}

fn parse_color_mix_stop(
    tokens: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<ColorMixStop, ParseError> {
    let value = parse_space_list_depth(tokens, depth)?;
    let is_pct_like = |v: &CssValue| match v {
        CssValue::Percentage(p) => p.is_finite() && (0.0..=100.0).contains(p),
        CssValue::Calc(expr) => is_calc_percentage_or_dynamic(expr),
        CssValue::Var { .. } => true,
        _ => false,
    };
    let mut value = value;
    match &mut value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } if items.len() == 2 => {
            let second = items.pop().unwrap();
            let first = items.pop().unwrap();
            if is_color_mix_color_like(&first) && is_pct_like(&second) {
                Ok(ColorMixStop {
                    color: first,
                    percentage: Some(second),
                })
            } else if is_pct_like(&first) && is_color_mix_color_like(&second) {
                Ok(ColorMixStop {
                    color: second,
                    percentage: Some(first),
                })
            } else {
                Err(ParseError::new("invalid `color-mix()` stop", offset))
            }
        }
        CssValue::List { .. } => Err(ParseError::new(
            "expected `<color>` or `<color> <percentage>` in `color-mix()` stop",
            offset,
        )),
        CssValue::Empty => Err(ParseError::new("empty `color-mix()` stop", offset)),
        other if is_color_mix_color_like(other) => Ok(ColorMixStop {
            color: std::mem::replace(other, CssValue::Empty),
            percentage: None,
        }),
        _ => Err(ParseError::new("invalid `color-mix()` color stop", offset)),
    }
}

fn tokens_contain_var_call(tokens: &[SpannedToken]) -> bool {
    tokens
        .iter()
        .any(|t| matches!(&t.token, CssToken::Function(f) if f.eq_ignore_ascii_case("var")))
}

fn starts_with_from_ident(tokens: &[SpannedToken]) -> bool {
    tokens
        .iter()
        .map(|t| &t.token)
        .find(|t| !matches!(t, CssToken::Whitespace))
        .is_some_and(|t| matches!(t, CssToken::Ident(kw) if kw.eq_ignore_ascii_case("from")))
}

pub(crate) use zenui_css_ir::value::{
    ColorChannelSlot, check_color_legacy_comma_nfa, check_color_mix_nfa, check_color_space_nfa,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelGrammar {
    Rgb,
    Hsl,
    Oklch,
}

impl ChannelGrammar {
    const fn slots(self) -> [ColorChannelSlot; 3] {
        match self {
            Self::Rgb => [
                ColorChannelSlot::NumPct,
                ColorChannelSlot::NumPct,
                ColorChannelSlot::NumPct,
            ],
            Self::Hsl => [
                ColorChannelSlot::AngleNum,
                ColorChannelSlot::NumPct,
                ColorChannelSlot::NumPct,
            ],
            Self::Oklch => [
                ColorChannelSlot::NumPct,
                ColorChannelSlot::NumPct,
                ColorChannelSlot::AngleNum,
            ],
        }
    }

    const fn rel_keywords(self) -> &'static [&'static str] {
        match self {
            Self::Rgb => &["r", "g", "b", "alpha"],
            Self::Hsl => &["h", "s", "l", "alpha"],
            Self::Oklch => &["l", "c", "h", "alpha"],
        }
    }
}

fn is_valid_slot_token(
    v: &CssValue,
    slot: ColorChannelSlot,
    legacy_comma: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    match v {
        CssValue::Var { .. } => true,
        CssValue::Ident(kw) => {
            (!legacy_comma && kw.eq_ignore_ascii_case("none"))
                || rel_keywords.is_some_and(|kws| kws.iter().any(|k| kw.eq_ignore_ascii_case(k)))
        }
        CssValue::Number(n) => {
            n.is_finite()
                && matches!(
                    slot,
                    ColorChannelSlot::NumPct
                        | ColorChannelSlot::AngleNum
                        | ColorChannelSlot::NumOnly
                )
        }
        CssValue::Percentage(p) => {
            p.is_finite() && matches!(slot, ColorChannelSlot::NumPct | ColorChannelSlot::PctOnly)
        }
        CssValue::Dimension { value, unit } => {
            matches!(slot, ColorChannelSlot::AngleNum)
                && value.is_finite()
                && matches!(unit, Unit::Deg | Unit::Rad | Unit::Grad | Unit::Turn)
        }
        CssValue::Calc(expr) => match (slot, infer_calc_dim_type(expr)) {
            (_, Some(CalcDimType::Dynamic)) => true,
            (ColorChannelSlot::NumPct, Some(CalcDimType::Concrete(v))) => {
                v.is_number() || v.is_percentage()
            }
            (ColorChannelSlot::AngleNum, Some(CalcDimType::Concrete(v))) => {
                v.is_number()
                    || (v.is_angle()
                        && v.percent_hint.is_none()
                        && (rel_keywords.is_some() || !v.uses_percent))
            }
            (ColorChannelSlot::NumOnly, Some(CalcDimType::Concrete(v))) => v.is_number(),
            (ColorChannelSlot::PctOnly, Some(CalcDimType::Concrete(v))) => v.is_percentage(),
            _ => false,
        },
        CssValue::Function { name, args } => {
            rel_keywords.is_some_and(|kws| check_relative_color_math_fn(name, args, slot, kws))
        }
        _ => false,
    }
}

fn is_color_mix_pct_token(v: &CssValue) -> bool {
    matches!(v, CssValue::Percentage(p) if p.is_finite() && (0.0..=100.0).contains(p))
        || matches!(v, CssValue::Calc(expr) if is_calc_percentage_or_dynamic(expr))
}

/// 优先按 CSS Color 4 严格解析通道颜色函数；仅当实参因包含 `var()` 而呈现不定长通道列表或
/// CSS Color 5 相对颜色语法（如 `rgb(var(--channels))`、`rgb(var(--rg), 0)`、`rgb(var(--ch) / 0.5)`、
/// `oklch(from red l c h / 50%)`）时通过精确位掩码 NFA 校验可达性并保留为符号级 `CssValue::Function`。
fn parse_channel_color_or_var(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
    strict_parse: fn(&[SpannedToken], usize, usize) -> Result<CssValue, ParseError>,
    grammar: ChannelGrammar,
) -> Result<CssValue, ParseError> {
    let allow_comma_syntax = matches!(grammar, ChannelGrammar::Rgb | ChannelGrammar::Hsl);
    match strict_parse(inner, offset, depth) {
        Ok(val) => Ok(val),
        Err(err) if tokens_contain_var_call(inner) || starts_with_from_ident(inner) => {
            let generic = parse_relative_color_generic(
                name,
                inner,
                offset,
                depth,
                Some(grammar.rel_keywords()),
            )?;
            let CssValue::Function { ref args, .. } = generic else {
                return Err(err);
            };
            if args.len() > 1 {
                if !allow_comma_syntax {
                    return Err(err);
                }
                let ok = check_color_legacy_comma_nfa(
                    args,
                    grammar == ChannelGrammar::Hsl,
                    |tok, slot| is_valid_slot_token(tok, slot, true, None),
                );
                return if ok { Ok(generic) } else { Err(err) };
            }
            let Some(single) = args.first() else {
                return Err(err);
            };
            let items: &[CssValue] = match single {
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } => items.as_slice(),
                other => std::slice::from_ref(other),
            };
            let slash_positions: Vec<usize> = items
                .iter()
                .enumerate()
                .filter_map(|(idx, v)| matches!(v, CssValue::Delim('/')).then_some(idx))
                .collect();
            if slash_positions.len() > 1 {
                return Err(err);
            }
            let is_relative_color = matches!(
                items.first(),
                Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("from")
            );
            if is_relative_color {
                let Some(origin) = items.get(1) else {
                    return Err(err);
                };
                if !is_color_mix_color_like(origin) {
                    return Err(err);
                }
                let origin_is_var = matches!(origin, CssValue::Var { .. });
                let rest = &items[2..];
                let (channels, after_slash) = match slash_positions.first().copied() {
                    Some(si) if si >= 2 => (&rest[..si - 2], Some(&rest[si - 1..])),
                    Some(_) => return Err(err),
                    None => (rest, None),
                };
                let rel_kws = grammar.rel_keywords();
                let ok = check_color_space_nfa(
                    channels,
                    after_slash,
                    grammar.slots(),
                    origin_is_var,
                    |tok, slot| is_valid_slot_token(tok, slot, false, Some(rel_kws)),
                );
                return if ok { Ok(generic) } else { Err(err) };
            }
            if !items.iter().any(|it| matches!(it, CssValue::Var { .. })) {
                return Err(err);
            }
            let (channels, after_slash) = match slash_positions.first().copied() {
                Some(si) if si > 0 => (&items[..si], Some(&items[si + 1..])),
                Some(_) => return Err(err),
                None => (items, None),
            };
            // 若首项就是 `var()`，展开后可引入 `from <color>`，故允许该颜色函数的相对颜色通道关键字。
            let rel_kws = matches!(items.first(), Some(CssValue::Var { .. }))
                .then_some(grammar.rel_keywords());
            let ok = check_color_space_nfa(
                channels,
                after_slash,
                grammar.slots(),
                false,
                |tok, slot| is_valid_slot_token(tok, slot, false, rel_kws),
            );
            if ok { Ok(generic) } else { Err(err) }
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn parse_rgb_or_var(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    parse_channel_color_or_var(name, inner, offset, depth, parse_rgb, ChannelGrammar::Rgb)
}

pub(crate) fn parse_hsl_or_var(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    parse_channel_color_or_var(name, inner, offset, depth, parse_hsl, ChannelGrammar::Hsl)
}

pub(crate) fn parse_oklch_or_var(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    parse_channel_color_or_var(
        "oklch",
        inner,
        offset,
        depth,
        parse_oklch,
        ChannelGrammar::Oklch,
    )
}

pub(crate) fn parse_other_color_fn(
    lower: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    if starts_with_from_ident(inner) || starts_with_var_call(inner) {
        let fixed_kws: Option<&'static [&'static str]> = match lower {
            "hwb" => Some(&["h", "w", "b", "alpha"]),
            "lab" | "oklab" => Some(&["l", "a", "b", "alpha"]),
            "lch" => Some(&["l", "c", "h", "alpha"]),
            _ => None,
        };
        parse_relative_color_generic(lower, inner, offset, depth, fixed_kws)
    } else {
        crate::value::parse_generic_function_args(lower, inner, offset, depth)
    }
}

/// `color-mix()` 在静态语法齐全时保持严格解析；仅在含直接 `var()` 时通过精确 13 状态
/// 位掩码 NFA 校验可达性并保留符号级 `Function`。
pub(crate) fn parse_color_mix_or_var(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    match parse_color_mix(inner, offset, depth) {
        Ok(val) => Ok(val),
        Err(err) if tokens_contain_var_call(inner) => {
            let generic =
                crate::value::parse_generic_function_args("color-mix", inner, offset, depth)?;
            let CssValue::Function { ref args, .. } = generic else {
                return Err(err);
            };
            if check_color_mix_nfa(args, is_color_mix_color_like, is_color_mix_pct_token) {
                Ok(generic)
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use crate::value::parse_value;

    #[test]
    fn symbolic_var_color_channels_reject_invalid_wrappers_and_units() {
        for bad in [
            "rgb(var(--x) garbage, 0)",
            "hsl(var(--h) 10px, 50%)",
            "hsl(var(--h), 50% 50%)",
            "rgb(calc(var(--x) + 1), 0)",
            "rgb(none, var(--gb))",
            "oklch(bogus(var(--x)))",
            "rgb(bogus(var(--x)))",
            "rgb(calc(1px + var(--x)))",
            "oklch(calc(1px + var(--x)))",
            "rgb(calc(var(--x) + 1))",
            "rgb((var(--x) 10px))",
            "rgb(255 0 / var(--a))",
            "color-mix(bogus(var(--x)))",
            "color-mix(in oklab, bogus(var(--x)))",
            "color-mix(in bogus(var(--x)), red, blue)",
            "color-mix(var(--x) garbage, red)",
            "color-mix(in srgb shorter var(--x), red, blue)",
            "color-mix(in srgb var(--x) shorter hue, red, blue)",
            "color-mix(in in var(--x), red, blue)",
            "color-mix(in oklab oklch var(--x), red, blue)",
            "color-mix(in hue var(--x), red, blue)",
            "color-mix(in oklch shorter hue var(--x) longer hue, red, blue)",
            "color-mix(in oklab, red blue var(--x))",
            "color-mix(in oklab, 10% 20% var(--x))",
            "color-mix(red 50%, blue 20% 30% var(--x))",
            "color-mix(red blue var(--x))",
            "color-mix(red, blue var(--x) green)",
            "color-mix(red, var(--x), blue)",
            "color-mix(in var(--s), red 150%, blue)",
            "rgb(from bogus(var(--x)))",
            "oklch(from bogus(var(--x)) 10px 20px)",
            "rgb(from var(--c) / )",
            "oklch(from var(--c) l c h / )",
            "rgb(from var(--c) 10px 20px 30px)",
            "rgb(from red 10px 20px 30px / var(--a))",
            "hsl(from red 50% s l / var(--a))",
            "oklch(from red 120deg c h / var(--a))",
            "hsl(50%, var(--sl))",
            "hsl(var(--hs), 120deg)",
            "hsl(50% var(--sl))",
            "oklch(120deg var(--ch))",
            "rgb(1 2 3 4 var(--x))",
            "oklch(0.5 0.1 120 0.5 var(--x))",
            "rgb(1 2 var(--x) 3 4 / 0.5)",
            "rgb(1 2 3 / 0.5 0.5 var(--x))",
            "rgb(1 2 3 / 0.5 var(--x) 0.5)",
            "oklch(0.5 0.1 120 / 0.5 0.5 var(--x))",
            "rgb(1 2 var(--x), 0)",
            "hsl(120deg 50% 50% var(--x) 120deg)",
            "rgb(from red 10px 20px 30px)",
            "hsl(from red 50% s l)",
            "oklch(from red 120deg c h)",
            "rgb(from red r g)",
            "rgb(from red r g b / )",
            "hsl(120deg var(--x) 120deg)",
            "hsl(0 var(--x) 120deg)",
            "hsl(120deg var(--x) 120deg, var(--y))",
            "hsl(from var(--c) 50% 50% 120deg)",
            "hsl(var(--x) 120deg 120deg)",
            "oklch(var(--x) 120deg 120deg)",
            "hsl(120deg, 50 var(--x))",
            "rgb(1 var(--x) 2 3 4)",
            "rgb(1 2 var(--x) 3 4)",
            "oklch(0.5 0.1 var(--x) 120 0.5)",
            "oklch(var(--l) 120deg 0.5)",
            "hsl(var(--x) 120deg)",
            "hsl(var(--x) 120deg 50%)",
            "hsl(from var(--c) 120deg)",
            "hsl(from var(--c) 120deg 50%)",
            "oklch(var(--x) 0.1 50%)",
            "oklch(var(--x) 0.5 0.1 50%)",
            "oklch(from var(--c) 0.1 50%)",
            "oklch(from var(--c) 0.5 0.1 50%)",
            "hsl(var(--x) 120deg, 50%)",
            "rgb(255, 50%, var(--b))",
            "rgb(100%, 0.5, var(--b))",
            "rgb(100%, 50%, 0.5, var(--a))",
            "rgb(255 var(--x) r)",
            "hsl(var(--x) r g b)",
            "hsl(from rgb(255, 0, 0) calc(h + 120deg) s l)",
            "hsl(from rgb(255, 0, 0) h calc(s - 50%) l)",
            "hsl(from rgb(255, 0, 0) calc(r + 10) s l)",
            "hsl(from rgb(255, 0, 0) calc(h + 10px) s l)",
            "hsl(from rgb(255, 0, 0) h calc(h * 1deg) l)",
            "rgb(from red calc(r - 50%) g b)",
            "oklch(from red l c calc(h + 30deg))",
        ] {
            assert!(
                parse_value(bad).is_err(),
                "invalid symbolic var() color expression must be rejected: `{bad}`"
            );
        }
        for ok in [
            "hsl(from rgb(255, 0, 0) calc(h + 120) s l)",
            "hwb(from rgb(255, 0, 0) calc(h + 240) w b)",
            "rgb(from red calc(r * 0.5) g b / calc(alpha / 2))",
            "oklch(from red calc(l + 0.1) min(c, 0.2) calc(h + 30))",
            "color(from color(display-p3 1 0 0) display-p3 calc(r * 0.5) g b)",
            "color(from color(xyz 0.5 0.5 0.5) xyz calc(x + 0.1) y z)",
            "rgb(var(--channels))",
            "rgb(var(--rg), 0)",
            "rgb(var(--r) 0, 0)",
            "rgb(calc(var(--r) + 1), var(--gb))",
            "rgb(var(--ch) / 0.5)",
            "rgb(1 2 3 var(--x) 0.5)",
            "rgb(1 2 3 / 0.5 var(--x))",
            "hsl(200deg, var(--sl))",
            "hsl(120deg, 50% var(--x))",
            "hsl(var(--h) 120deg var(--sl))",
            "hsl(var(--h), 50)",
            "hsl(120deg, var(--s), 50)",
            "hsl(var(--origin) h s l)",
            "rgb(var(--a), 50%, 0.5)",
            "rgb(100%, var(--gb), 0.5)",
            "rgb(var(--r) 50%, 50%, 0.5)",
            "rgb(255, var(--g), 50%)",
            "rgb(var(--origin) r g b / alpha)",
            "oklch(var(--channels))",
            "oklch(var(--l) 120deg var(--slash) 0.5)",
            "oklch(var(--l) 120deg / 50%)",
            "rgb(from red r g b)",
            "rgb(from rgb(0 0 0 / 0.1) r g b / 50%)",
            "rgb(from currentcolor r g b)",
            "hsl(from red h s l / alpha)",
            "oklch(from red l c h / 50%)",
            "rgb(from var(--c))",
            "rgb(from var(--c) var(--ch))",
            "rgb(from var(--c) r g b / r)",
            "oklch(from var(--c) l c h / 50%)",
            "oklch(from var(--c) var(--lch))",
            "oklch(from var(--c) var(--lch) / 50%)",
            "oklch(from red calc(0.5 + var(--dl)) c h)",
            "color-mix(var(--all))",
            "color-mix(in oklab, var(--stops))",
            "color-mix(in var(--space), red, blue)",
            "color-mix(in var(--s) shorter hue, red, blue)",
            "color-mix(in oklch var(--m) hue, red, blue)",
            "color-mix(in oklab, red var(--x) blue)",
            "color-mix(in oklab, red 50% var(--x))",
            "color-mix(var(--method), red 20%, blue)",
        ] {
            assert!(
                parse_value(ok).is_ok(),
                "valid symbolic var() color expression must parse: `{ok}`"
            );
        }
    }
}

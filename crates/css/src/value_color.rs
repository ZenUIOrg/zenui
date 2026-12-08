//! CSS 颜色函数（`rgb`/`rgba`/`hsl`/`hsla`/`oklch`/`color-mix`）的严格通道文法解析。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::value::{
    ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod, ListSeparator, Unit,
    parse_component_depth, parse_space_list_depth, split_top_level_commas,
};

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
        CssValue::Calc(_) | CssValue::Var { .. } => true,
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
        let has_num = channels.iter().any(|c| matches!(c, CssValue::Number(_)));
        let has_pct = channels
            .iter()
            .any(|c| matches!(c, CssValue::Percentage(_)));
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

pub(crate) fn parse_color_mix(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let parts = split_top_level_commas(inner)?;
    if parts.len() != 3 {
        return Err(ParseError::new(
            "`color-mix()` expects `in <colorspace>, <color1>, <color2>`",
            offset,
        ));
    }
    let header: Vec<&CssToken> = parts[0]
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    let (space, hue_method) = match header.as_slice() {
        [CssToken::Ident(in_kw), CssToken::Ident(space_name)]
            if in_kw.eq_ignore_ascii_case("in") =>
        {
            let space = ColorSpace::from_css(space_name).ok_or_else(|| {
                ParseError::new(
                    format!("unsupported `color-mix()` color space `{space_name}`"),
                    offset,
                )
            })?;
            (space, None)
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
            (space, Some(method))
        }
        _ => {
            return Err(ParseError::new(
                "`color-mix()` must start with `in <colorspace> [<shorter|longer|increasing|decreasing> hue]`",
                offset,
            ));
        }
    };
    let left = parse_color_mix_stop(parts[1], offset, depth)?;
    let right = parse_color_mix_stop(parts[2], offset, depth)?;
    if matches!(left.percentage, Some(CssValue::Percentage(p)) if p == 0.0)
        && matches!(right.percentage, Some(CssValue::Percentage(p)) if p == 0.0)
    {
        return Err(ParseError::new(
            "`color-mix()` stop percentages cannot both be `0%`",
            offset,
        ));
    }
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
            "oklab" | "lab" | "lch" | "hwb" | "color" | "light-dark"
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
        CssValue::Calc(_) | CssValue::Var { .. } => true,
        _ => false,
    };
    match value {
        CssValue::List {
            separator: ListSeparator::Space,
            mut items,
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
        color if is_color_mix_color_like(&color) => Ok(ColorMixStop {
            color,
            percentage: None,
        }),
        _ => Err(ParseError::new("invalid `color-mix()` color stop", offset)),
    }
}

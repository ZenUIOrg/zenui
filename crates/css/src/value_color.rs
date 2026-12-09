//! CSS 颜色函数（`rgb`/`rgba`/`hsl`/`hsla`/`oklch`/`color-mix`）的严格通道文法解析。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::value::{
    CalcExpr, ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod, ListSeparator,
    Unit, parse_component_depth, parse_space_list_depth, split_top_level_commas,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CalcChannelType {
    Number,
    Percentage,
    Angle,
    Dynamic,
}

fn combine_calc_channel(a: CalcChannelType, b: CalcChannelType) -> Option<CalcChannelType> {
    use CalcChannelType as T;
    match (a, b) {
        (T::Dynamic, x) | (x, T::Dynamic) => Some(x),
        (x, y) if x == y => Some(x),
        _ => None,
    }
}

fn infer_color_calc_type(expr: &CalcExpr) -> Option<CalcChannelType> {
    use CalcChannelType as T;
    match expr {
        CalcExpr::Number(_) => Some(T::Number),
        CalcExpr::Percentage(_) => Some(T::Percentage),
        CalcExpr::Dimension { unit, .. } => {
            matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad).then_some(T::Angle)
        }
        CalcExpr::Var { .. } => Some(T::Dynamic),
        CalcExpr::Neg(a) => infer_color_calc_type(a),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) => {
            combine_calc_channel(infer_color_calc_type(a)?, infer_color_calc_type(b)?)
        }
        CalcExpr::Mul(a, b) => match (infer_color_calc_type(a)?, infer_color_calc_type(b)?) {
            (T::Number, x) | (x, T::Number) | (T::Dynamic, x) | (x, T::Dynamic) => Some(x),
            _ => None,
        },
        CalcExpr::Div(a, b) => {
            let ta = infer_color_calc_type(a)?;
            let tb = infer_color_calc_type(b)?;
            matches!(tb, T::Number | T::Dynamic).then_some(ta)
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
            let mut iter = xs.iter();
            let mut acc = infer_color_calc_type(iter.next()?)?;
            for item in iter {
                acc = combine_calc_channel(acc, infer_color_calc_type(item)?)?;
            }
            Some(acc)
        }
        CalcExpr::Clamp(a, b, c) => combine_calc_channel(
            combine_calc_channel(infer_color_calc_type(a)?, infer_color_calc_type(b)?)?,
            infer_color_calc_type(c)?,
        ),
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
            let Some(ty) = infer_color_calc_type(expr) else {
                return false;
            };
            match kind {
                ChannelKind::NumberOrPercent => matches!(
                    ty,
                    CalcChannelType::Number
                        | CalcChannelType::Percentage
                        | CalcChannelType::Dynamic
                ),
                ChannelKind::PercentOnly => {
                    matches!(ty, CalcChannelType::Percentage | CalcChannelType::Dynamic)
                }
                ChannelKind::AngleOrNumber => matches!(
                    ty,
                    CalcChannelType::Angle | CalcChannelType::Number | CalcChannelType::Dynamic
                ),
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
                || matches!(c, CssValue::Calc(e) if infer_color_calc_type(e) == Some(CalcChannelType::Number))
        };
        let is_definite_pct = |c: &CssValue| {
            matches!(c, CssValue::Percentage(_))
                || matches!(c, CssValue::Calc(e) if infer_color_calc_type(e) == Some(CalcChannelType::Percentage))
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
        CssValue::Calc(expr) => matches!(
            infer_color_calc_type(expr),
            Some(CalcChannelType::Percentage | CalcChannelType::Dynamic)
        ),
        CssValue::Var { .. } => true,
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

fn tokens_contain_var_call(tokens: &[SpannedToken]) -> bool {
    tokens
        .iter()
        .any(|t| matches!(&t.token, CssToken::Function(f) if f.eq_ignore_ascii_case("var")))
}

/// 优先按 CSS Color 4 严格解析通道颜色函数；仅当实参因包含 `var()` 而呈现不定长通道列表
/// （如 `rgb(var(--channels))`、`rgb(var(--rg), 0)`、`rgb(var(--ch) / 0.5)`、`oklch(var(--channels))`）
/// 时保留为符号级 `CssValue::Function`（仍严格校验全部 `var()` 语法与括号平衡）；
/// 已写全 3/4 个显式通道参数的调用继续执行严格静态通道类型校验。
fn parse_channel_color_or_var(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
    strict_parse: fn(&[SpannedToken], usize, usize) -> Result<CssValue, ParseError>,
    allow_comma_syntax: bool,
) -> Result<CssValue, ParseError> {
    match strict_parse(inner, offset, depth) {
        Ok(val) => Ok(val),
        Err(err) if tokens_contain_var_call(inner) => {
            let generic = crate::value::parse_generic_function_args(name, inner, offset, depth)?;
            let CssValue::Function { ref args, .. } = generic else {
                return Err(err);
            };
            if args.len() > 1 {
                // 仅允许传统逗号语法函数（rgb/rgba/hsl/hsla）在含 `var()` 时退化为 2 段逗号实参
                // （如 `rgb(var(--rg), 0)`）；3–4 段已由严格解析校验，>= 5 段或非逗号函数（如 `oklch`）
                // 含顶层逗号在任何 `var()` 替换下都无法合法。
                return if allow_comma_syntax && args.len() == 2 {
                    Ok(generic)
                } else {
                    Err(err)
                };
            }
            let fixed_arity = if let Some(CssValue::List {
                separator: ListSeparator::Space,
                items,
            }) = args.first()
            {
                let slash_count = items
                    .iter()
                    .filter(|v| matches!(v, CssValue::Delim('/')))
                    .count();
                if slash_count > 1 {
                    return Err(err);
                }
                let three_channels = items.len() == 3 && slash_count == 0;
                let three_with_alpha = items.len() == 5
                    && matches!(items[3], CssValue::Delim('/'))
                    && slash_count == 1;
                three_channels || three_with_alpha
            } else {
                false
            };
            if fixed_arity { Err(err) } else { Ok(generic) }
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
    parse_channel_color_or_var(name, inner, offset, depth, parse_rgb, true)
}

pub(crate) fn parse_hsl_or_var(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    parse_channel_color_or_var(name, inner, offset, depth, parse_hsl, true)
}

pub(crate) fn parse_oklch_or_var(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    parse_channel_color_or_var("oklch", inner, offset, depth, parse_oklch, false)
}

/// `color-mix()` 在 3 段逗号参数齐全时保持严格校验（拒绝 `color-mix(in oklab, var(--c) calc(1px), transparent)`），
/// 仅在含 `var()` 导致逗号段数少于 3（如 `color-mix(in oklab, var(--stops))`）或第 1 段插值方法本身含 `var()`
/// （如 `color-mix(var(--method), red, blue)`、`color-mix(in var(--space), red, blue)`，同时仍严格校验两侧色标）时
/// 保留符号级 `Function`。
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
            if args.len() < 3 {
                Ok(generic)
            } else if args.len() == 3 {
                let parts = split_top_level_commas(inner)?;
                if parts.len() == 3
                    && tokens_contain_var_call(parts[0])
                    && parse_color_mix_stop(parts[1], offset, depth).is_ok()
                    && parse_color_mix_stop(parts[2], offset, depth).is_ok()
                {
                    Ok(generic)
                } else {
                    Err(err)
                }
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

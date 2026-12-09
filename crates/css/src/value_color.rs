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

fn space_slice(v: &CssValue) -> Option<&[CssValue]> {
    match v {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => Some(items.as_slice()),
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
        | CssValue::Empty => None,
        other => Some(std::slice::from_ref(other)),
    }
}

fn has_direct_var(v: &CssValue) -> bool {
    space_slice(v).is_some_and(|items| items.iter().any(|it| matches!(it, CssValue::Var { .. })))
}

fn value_has_top_level_slash(v: &CssValue) -> bool {
    match v {
        CssValue::Delim('/') => true,
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items
            .iter()
            .any(|item| matches!(item, CssValue::Delim('/'))),
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelGrammar {
    Rgb,
    Hsl,
    Oklch,
}

fn is_valid_fixed_channel_token(
    v: &CssValue,
    grammar: ChannelGrammar,
    after_slash: bool,
    legacy_comma: bool,
) -> bool {
    let allow_angle =
        !after_slash && matches!(grammar, ChannelGrammar::Hsl | ChannelGrammar::Oklch);
    match v {
        CssValue::Var { .. } => true,
        CssValue::Number(n) => n.is_finite(),
        CssValue::Percentage(p) => p.is_finite(),
        CssValue::Dimension { value, unit } if allow_angle => {
            value.is_finite() && matches!(unit, Unit::Deg | Unit::Rad | Unit::Grad | Unit::Turn)
        }
        CssValue::Ident(kw) if !legacy_comma && kw.eq_ignore_ascii_case("none") => true,
        CssValue::Calc(expr) => match infer_color_calc_type(expr) {
            Some(
                CalcChannelType::Number | CalcChannelType::Percentage | CalcChannelType::Dynamic,
            ) => true,
            Some(CalcChannelType::Angle) => allow_angle,
            None => false,
        },
        _ => false,
    }
}

fn is_color_mix_method_keyword(v: &CssValue) -> bool {
    let CssValue::Ident(kw) = v else {
        return false;
    };
    let lower = kw.to_ascii_lowercase();
    lower == "in"
        || lower == "hue"
        || ColorSpace::from_css(&lower).is_some()
        || HueInterpolationMethod::from_css(&lower).is_some()
}

fn is_valid_var_color_mix_method_ast(v: &CssValue) -> bool {
    let Some(items) = space_slice(v) else {
        return false;
    };
    if !items.iter().any(|it| matches!(it, CssValue::Var { .. })) {
        return false;
    }
    let first_ok = matches!(items.first(), Some(CssValue::Var { .. }))
        || matches!(items.first(), Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("in"));
    first_ok
        && items
            .iter()
            .all(|it| matches!(it, CssValue::Var { .. }) || is_color_mix_method_keyword(it))
}

fn is_color_mix_stop_token(v: &CssValue) -> bool {
    is_color_mix_color_like(v)
        || matches!(v, CssValue::Percentage(p) if p.is_finite() && (0.0..=100.0).contains(p))
        || matches!(
            v,
            CssValue::Calc(expr)
                if matches!(
                    infer_color_calc_type(expr),
                    Some(CalcChannelType::Percentage | CalcChannelType::Dynamic)
                )
        )
}

fn is_valid_var_color_mix_stop_part_ast(v: &CssValue) -> bool {
    let Some(items) = space_slice(v) else {
        return false;
    };
    items.iter().any(|it| matches!(it, CssValue::Var { .. }))
        && items.iter().all(is_color_mix_stop_token)
}

fn is_valid_var_color_mix_head_ast(v: &CssValue) -> bool {
    let Some(items) = space_slice(v) else {
        return false;
    };
    items.iter().any(|it| matches!(it, CssValue::Var { .. }))
        && items
            .iter()
            .all(|it| is_color_mix_method_keyword(it) || is_color_mix_stop_token(it))
}

/// 优先按 CSS Color 4 严格解析通道颜色函数；仅当实参因包含直接 `var()` 而呈现不定长通道列表
/// （如 `rgb(var(--channels))`、`rgb(var(--rg), 0)`、`rgb(var(--ch) / 0.5)`、`oklch(var(--channels))`）
/// 时保留为符号级 `CssValue::Function`（仍严格校验全部 `var()` 语法、固定通道合法性与括号/斜杠约束）；
/// 已写全 3/4 个显式通道参数的调用继续执行严格静态通道类型校验。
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
        Err(err) if tokens_contain_var_call(inner) => {
            let generic = crate::value::parse_generic_function_args(name, inner, offset, depth)?;
            let CssValue::Function { ref args, .. } = generic else {
                return Err(err);
            };
            if args.len() > 1 {
                // 仅允许传统逗号语法函数（rgb/rgba/hsl/hsla）在含直接 `var()` 时退化为 2 段逗号实参
                // （如 `rgb(var(--rg), 0)`），禁止携带 `/` 且要求每段内所有子项符合通道文法；
                // 3–4 段已由严格解析校验，>= 5 段或非逗号函数（如 `oklch`）含顶层逗号永不合法。
                if !(allow_comma_syntax && args.len() == 2) {
                    return Err(err);
                }
                if args.iter().any(value_has_top_level_slash)
                    || !args.iter().any(has_direct_var)
                    || !args.iter().all(|arg| {
                        let Some(items) = space_slice(arg) else {
                            return false;
                        };
                        if items.len() > 1
                            && !items.iter().any(|it| matches!(it, CssValue::Var { .. }))
                        {
                            return false;
                        }
                        items
                            .iter()
                            .all(|it| is_valid_fixed_channel_token(it, grammar, false, true))
                    })
                {
                    return Err(err);
                }
                return Ok(generic);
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
            let fixed_arity = (items.len() == 3 && slash_positions.is_empty())
                || (items.len() == 5 && slash_positions.as_slice() == [3]);
            if fixed_arity {
                return Err(err);
            }
            // CSS Color 5 相对颜色语法（如 `oklch(from var(--c) l c h / 50%)`）保留为符号函数。
            let is_relative_color = matches!(
                items.first(),
                Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("from")
            );
            if !is_relative_color {
                if !items.iter().any(|it| matches!(it, CssValue::Var { .. })) {
                    return Err(err);
                }
                if let Some(&slash_idx) = slash_positions.first() {
                    let before = &items[..slash_idx];
                    let after = &items[slash_idx + 1..];
                    if before.is_empty() || after.is_empty() {
                        return Err(err);
                    }
                    let before_has_var = before.iter().any(|it| matches!(it, CssValue::Var { .. }));
                    if (!before_has_var && before.len() != 3)
                        || !before
                            .iter()
                            .all(|it| is_valid_fixed_channel_token(it, grammar, false, false))
                    {
                        return Err(err);
                    }
                    let after_has_var = after.iter().any(|it| matches!(it, CssValue::Var { .. }));
                    if (!after_has_var && after.len() != 1)
                        || !after
                            .iter()
                            .all(|it| is_valid_fixed_channel_token(it, grammar, true, false))
                    {
                        return Err(err);
                    }
                } else if !items
                    .iter()
                    .all(|it| is_valid_fixed_channel_token(it, grammar, false, false))
                {
                    return Err(err);
                }
            }
            Ok(generic)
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

/// `color-mix()` 在 2/3 段逗号参数齐全时保持严格校验；
/// 仅在含直接 `var()` 导致逗号段数不足（如 `color-mix(var(--all))`、`color-mix(in oklab, var(--stops))`）
/// 或第 1 段插值方法为合理的 `var()` 形式（`var(...)` 或 `in ... var(...)` 且两侧色标均合法）时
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
            let parts = split_top_level_commas(inner)?;
            match args.len() {
                1 if is_valid_var_color_mix_head_ast(&args[0]) => Ok(generic),
                2 if parts.len() == 2 => {
                    let valid_header_and_var = (parse_color_mix_header(parts[0], offset).is_ok()
                        || is_valid_var_color_mix_method_ast(&args[0]))
                        && is_valid_var_color_mix_stop_part_ast(&args[1]);
                    let valid_stop_and_var = (parse_color_mix_stop(parts[0], offset, depth)
                        .is_ok()
                        && is_valid_var_color_mix_stop_part_ast(&args[1]))
                        || (is_valid_var_color_mix_head_ast(&args[0])
                            && parse_color_mix_stop(parts[1], offset, depth).is_ok());
                    if valid_header_and_var || valid_stop_and_var {
                        Ok(generic)
                    } else {
                        Err(err)
                    }
                }
                3 if parts.len() == 3 => {
                    if is_valid_var_color_mix_method_ast(&args[0])
                        && parse_color_mix_stop(parts[1], offset, depth).is_ok()
                        && parse_color_mix_stop(parts[2], offset, depth).is_ok()
                    {
                        Ok(generic)
                    } else {
                        Err(err)
                    }
                }
                _ => Err(err),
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
        ] {
            assert!(
                parse_value(bad).is_err(),
                "invalid symbolic var() color expression must be rejected: `{bad}`"
            );
        }
        for ok in [
            "rgb(var(--channels))",
            "rgb(var(--rg), 0)",
            "rgb(var(--r) 0, 0)",
            "rgb(calc(var(--r) + 1), var(--gb))",
            "rgb(var(--ch) / 0.5)",
            "hsl(200deg, var(--sl))",
            "oklch(var(--channels))",
            "oklch(from var(--c) l c h / 50%)",
            "color-mix(var(--all))",
            "color-mix(in oklab, var(--stops))",
            "color-mix(in var(--space), red, blue)",
            "color-mix(var(--method), red 20%, blue)",
        ] {
            assert!(
                parse_value(ok).is_ok(),
                "valid symbolic var() color expression must parse: `{ok}`"
            );
        }
    }
}
